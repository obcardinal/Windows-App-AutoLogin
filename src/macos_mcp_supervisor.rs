use crate::macos_ax::desktops::DesktopLaunch;
use crate::macos_mcp::McpError;
use crate::models::Account;
use crate::single_instance::{normalized_mcp_company, LocalIpcCommand, McpAccount, McpResponse};
use crate::{desktop_shortcuts, LightweightSupervisor};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

impl LightweightSupervisor {
    pub(super) fn handle_mcp_command(
        &mut self,
        command: LocalIpcCommand,
    ) -> Result<McpResponse, McpError> {
        self.handle_mcp_command_with(command, Self::start_desktop_launch)
    }

    fn handle_mcp_command_with(
        &mut self,
        command: LocalIpcCommand,
        start_launch: impl FnOnce(&mut Self, DesktopLaunch) -> anyhow::Result<()>,
    ) -> Result<McpResponse, McpError> {
        let client = match &command {
            LocalIpcCommand::McpStatus(client) => Some(*client),
            LocalIpcCommand::McpListAccounts(client)
            | LocalIpcCommand::McpEnter { client, .. }
            | LocalIpcCommand::McpOpenVm { client, .. } => *client,
            _ => return Err(McpError::Unavailable),
        };
        if client.is_some_and(|p| !self.config.settings.mcp_client_enabled(p)) {
            return Err(McpError::Disabled);
        }
        if matches!(command, LocalIpcCommand::McpStatus(_)) {
            return Ok(McpResponse::Accepted);
        }
        if self.exit_requested
            || !self.storage_recovery_ready
            || self.storage_recovery_sticky_blocked
        {
            return Err(McpError::Unavailable);
        }
        if self.settings_mutation_active || self.monitor_pause_transition_active() {
            return Err(McpError::Busy);
        }
        let mut accounts = available_accounts(&self.config.accounts);
        let account = match command {
            LocalIpcCommand::McpListAccounts(_) => return Ok(listed_accounts(accounts)),
            LocalIpcCommand::McpEnter { account_id, .. } => accounts
                .remove(&account_id)
                .ok_or(McpError::AccountUnavailable)?,
            LocalIpcCommand::McpOpenVm { company, .. } => {
                let Some(company) = normalized_mcp_company(&company) else {
                    return Ok(McpResponse::Accounts(Vec::new()));
                };
                let company = company.to_lowercase();
                accounts.retain(|_, account| {
                    email_domain(&account.username)
                        .is_some_and(|domain| domain.to_lowercase().contains(&company))
                });
                if accounts.len() != 1 {
                    return Ok(listed_accounts(accounts));
                }
                accounts
                    .pop_first()
                    .expect("exactly one matching account")
                    .1
            }
            _ => return Err(McpError::Unavailable),
        };
        if self.desktop_launch_busy() {
            return Err(McpError::Busy);
        }
        if !self.accessibility_trusted {
            return Err(McpError::AccessibilityRequired);
        }
        let launch = DesktopLaunch::for_account(account, &self.config.accounts);
        start_launch(self, launch).map_err(|error| {
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
            {
                McpError::Busy
            } else {
                tracing::warn!(%error, "Could not start a desktop requested via MCP");
                McpError::Unavailable
            }
        })?;
        Ok(McpResponse::Accepted)
    }
}

fn email_domain(username: &str) -> Option<&str> {
    let (local, domain) = username.trim().split_once('@')?;
    let valid_domain = domain.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    });
    (!local.is_empty()
        && !local.chars().any(|c| c.is_control() || c.is_whitespace())
        && valid_domain)
        .then_some(domain)
}

fn listed_accounts(accounts: BTreeMap<Uuid, &Account>) -> McpResponse {
    McpResponse::Accounts(
        accounts
            .into_iter()
            .map(|(id, account)| McpAccount {
                id: id.to_string(),
                email: account.username.clone(),
            })
            .collect(),
    )
}

fn account_handle(id: &str) -> Uuid {
    Uuid::parse_str(id).unwrap_or_else(|_| {
        // Older stores may use arbitrary IDs. Give them stable, bounded opaque handles.
        let hash = Sha256::digest(id.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash[..16]);
        uuid::Builder::from_custom_bytes(bytes).into_uuid()
    })
}

fn available_accounts(accounts: &[Account]) -> BTreeMap<Uuid, &Account> {
    let mut by_handle = BTreeMap::new();
    for account in accounts.iter().filter(|a| !a.id.trim().is_empty()) {
        by_handle
            .entry(account_handle(&account.id))
            .and_modify(|unique| *unique = None)
            .or_insert(Some(account));
    }
    // Detect ambiguous identities against the whole configuration, including disabled rows.
    by_handle
        .into_iter()
        .filter_map(|(id, account)| {
            let account = account?;
            (account.enabled
                && !account.username.trim().is_empty()
                && desktop_shortcuts::linked_desktop(account))
            .then_some((id, account))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(id: &str) -> Account {
        let mut account = Account::new("person@example.test");
        account.id = id.to_owned();
        account.vm_target = "Desktop".into();
        account.vm_device_id = "workspace:test".into();
        account
    }

    #[test]
    fn listing_and_enter_share_stable_unique_enabled_desktop_handles() {
        let id = Uuid::new_v4();
        let canonical = linked(&id.to_string());
        let legacy = linked("previous-account-id");
        let mut disabled = linked("disabled");
        disabled.enabled = false;
        let mut unlinked = linked("not configured");
        unlinked.vm_device_id.clear();
        let mut nameless = linked("nameless");
        nameless.username.clear();
        let accounts = [
            legacy.clone(),
            disabled,
            canonical.clone(),
            unlinked,
            nameless,
        ];
        let listed = available_accounts(&accounts);
        let legacy_id = account_handle(&legacy.id);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[&id], &canonical);
        assert_eq!(listed[&legacy_id], &legacy);

        let mut conflicting = linked(&legacy_id.to_string());
        conflicting.enabled = false;
        assert!(available_accounts(&[conflicting, legacy]).is_empty());
        assert!(available_accounts(&[canonical.clone(), canonical]).is_empty());
    }

    fn test_supervisor(accounts: Vec<Account>) -> LightweightSupervisor {
        let (worker_tx, _) = tokio::sync::mpsc::channel(8);
        let (_, events) = tokio::sync::mpsc::channel(8);
        let (tray_tx, tray_rx) = std::sync::mpsc::channel();
        LightweightSupervisor::new(
            worker_tx,
            events,
            tray_tx,
            tray_rx,
            crate::background::WorkerInvalidator::new(),
            crate::models::AppConfig {
                accounts,
                ..Default::default()
            },
            None,
        )
    }

    #[test]
    fn open_vm_by_company_resolves_only_live_eligible_email_domains() {
        let account = |id, email: &str| {
            let mut account = linked(id);
            account.username = email.into();
            account
        };
        let first = account("work", "alex@Eu.ConToso.test");
        let second = account("other", "sam@contoso.test");
        let mut disabled = account("off", "chris@contoso.test");
        disabled.enabled = false;
        let mut unlinked = account("unlinked", "jo@contoso.test");
        unlinked.vm_device_id.clear();
        let mut supervisor = test_supervisor(vec![
            first.clone(),
            disabled,
            unlinked,
            account("name-only", "contoso@example.test"),
            account("invalid", "someone@example.test@contoso.test"),
        ]);
        let open = |company: &str| LocalIpcCommand::McpOpenVm {
            client: Some(crate::macos_mcp_clients::Provider::Cursor),
            company: company.into(),
        };
        let no_launch =
            |_: &mut LightweightSupervisor, _: DesktopLaunch| panic!("Unexpected desktop launch");
        supervisor.accessibility_trusted = true;
        for company in ["", "   ", "unknown-company", "alex", "someone@example.test"] {
            assert_eq!(
                supervisor.handle_mcp_command_with(open(company), no_launch),
                Ok(McpResponse::Accounts(Vec::new()))
            );
        }
        supervisor.config.settings.mcp_cursor_enabled = false;
        assert_eq!(
            supervisor.handle_mcp_command_with(open("contos"), no_launch),
            Err(McpError::Disabled)
        );
        supervisor.config.settings.mcp_cursor_enabled = true;
        supervisor.accessibility_trusted = false;
        assert_eq!(
            supervisor.handle_mcp_command_with(open("contos"), no_launch),
            Err(McpError::AccessibilityRequired)
        );
        supervisor.accessibility_trusted = true;
        supervisor.settings_mutation_active = true;
        assert_eq!(
            supervisor.handle_mcp_command_with(open("contos"), no_launch),
            Err(McpError::Busy)
        );
        supervisor.settings_mutation_active = false;
        let mut launches = 0;
        let result = supervisor.handle_mcp_command_with(open("  CoNToS  "), |_, _| {
            launches += 1;
            Ok(())
        });
        assert_eq!(result, Ok(McpResponse::Accepted));
        assert_eq!(launches, 1);
        supervisor.config.accounts.push(second.clone());
        let Ok(McpResponse::Accounts(mut choices)) =
            supervisor.handle_mcp_command_with(open("contoso"), no_launch)
        else {
            panic!("Expected ambiguous accounts")
        };
        choices.sort_by(|a, b| a.email.cmp(&b.email));
        assert_eq!(
            choices,
            vec![
                McpAccount {
                    id: account_handle(&first.id).to_string(),
                    email: first.username
                },
                McpAccount {
                    id: account_handle(&second.id).to_string(),
                    email: second.username
                },
            ]
        );
    }

    #[test]
    fn mcp_requests_use_live_settings_and_only_accept_an_available_desktop_once() {
        let account_id = Uuid::new_v4();
        let mut supervisor = test_supervisor(vec![linked(&account_id.to_string())]);
        use crate::macos_mcp_clients::Provider;
        let client = Some(Provider::Cursor);
        let list = || LocalIpcCommand::McpListAccounts(client);
        let status = || LocalIpcCommand::McpStatus(Provider::Cursor);
        let enter = || LocalIpcCommand::McpEnter { client, account_id };
        let check = |supervisor: &mut LightweightSupervisor, command| {
            supervisor.handle_mcp_command_with(command, |_, _| panic!("Unexpected desktop launch"))
        };
        assert!(check(&mut supervisor, list()).is_ok());
        assert_eq!(check(&mut supervisor, status()), Ok(McpResponse::Accepted));
        supervisor.config.settings.mcp_cursor_enabled = false;
        assert_eq!(check(&mut supervisor, status()), Err(McpError::Disabled));
        assert!(check(&mut supervisor, LocalIpcCommand::McpListAccounts(None)).is_ok());
        assert!(check(
            &mut supervisor,
            LocalIpcCommand::McpListAccounts(Some(Provider::Codex))
        )
        .is_ok());
        assert_eq!(check(&mut supervisor, list()), Err(McpError::Disabled));
        assert_eq!(check(&mut supervisor, enter()), Err(McpError::Disabled));
        supervisor.config.settings.mcp_cursor_enabled = true;
        let Ok(McpResponse::Accounts(available)) = check(&mut supervisor, list()) else {
            panic!("expected accounts")
        };
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].id, account_id.to_string());
        assert_eq!(available[0].email, "person@example.test");
        supervisor.settings_mutation_active = true;
        assert_eq!(check(&mut supervisor, status()), Ok(McpResponse::Accepted));
        assert_eq!(check(&mut supervisor, enter()), Err(McpError::Busy));
        assert_eq!(check(&mut supervisor, list()), Err(McpError::Busy));
        supervisor.settings_mutation_active = false;
        supervisor.accessibility_trusted = false;
        assert_eq!(
            check(&mut supervisor, enter()),
            Err(McpError::AccessibilityRequired)
        );
        supervisor.accessibility_trusted = true;
        let blocked = |_: &mut LightweightSupervisor, _: DesktopLaunch| {
            Err(std::io::Error::from(std::io::ErrorKind::WouldBlock).into())
        };
        assert_eq!(
            supervisor.handle_mcp_command_with(enter(), blocked),
            Err(McpError::Busy)
        );
        let accepted = supervisor.handle_mcp_command_with(enter(), |supervisor, _| {
            supervisor.desktop_launch = Some(std::thread::spawn(|| Ok(false)));
            Ok(())
        });
        assert_eq!(accepted, Ok(McpResponse::Accepted));
        assert_eq!(check(&mut supervisor, enter()), Err(McpError::Busy));
        supervisor.config.accounts[0].enabled = false;
        assert_eq!(
            check(&mut supervisor, enter()),
            Err(McpError::AccountUnavailable)
        );
        supervisor.config.settings.mcp_cursor_enabled = false;
        assert_eq!(check(&mut supervisor, list()), Err(McpError::Disabled));
    }
}
