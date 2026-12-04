# <img src="assets/icon.png" width="40" height="40" align="top" alt=""> Windows App AutoLogin

Windows App AutoLogin fills the password prompt when you reconnect to a work desktop in Microsoft Windows App. It runs in the macOS menu bar or Windows system tray. You choose which accounts it can use and can pause autofill with **Stop Monitor**.

<img src="docs/images/accounts-screen.webp" width="500" alt="Accounts on macOS with Monitor running. Autofill is enabled for the first example account and disabled for the second.">

## How your password is protected

### Where passwords are stored

AutoLogin stores passwords in **macOS Keychain** or **Windows Credential Manager** by default. On Windows, DPAPI ties each new credential to your Windows user. Account emails, desktop links and preferences are saved separately in the local settings file.

If you choose encrypted file storage, AutoLogin encrypts each password with AES-256-GCM and generates a fresh key each time you save it. The key stays in the system credential store, so a copy of the file alone is insufficient to read the passwords.

### Which window can receive a password

1. **Verify the client.** AutoLogin checks the running application's Microsoft signature and installation path, then identifies the credential prompt that belongs to it.
2. **Match the account.** The email shown in the prompt must match exactly one enabled account. Only then does AutoLogin retrieve that account's password. If the email is missing or ambiguous, the prompt stays open for you.
3. **Verify the field.** Just before entry, AutoLogin rechecks the prompt and the field identified as secure by the operating system. It sends the password directly to the Microsoft client, keeping it out of the clipboard and diagnostic reports.

These checks run on your computer. The Microsoft client handles authentication. [Credential storage implementation](src/storage/mod.rs) · [Autofill checks](src/debug_fill.rs)

On macOS, AutoLogin can fill a verified Windows App password prompt while you work in another app. To make autofill wait until you bring the sign-in window forward, turn on **Settings → Security → Only autofill when Windows App is in front**. This option is off by default.

## Get started

| Platform | Download | Install |
| --- | --- | --- |
| macOS 11+, Apple Silicon | [macOS v1.2.0](https://github.com/obcardinal/Windows-App-AutoLogin/releases/tag/v1.2.0) | Extract the ZIP and move `Windows App AutoLogin.app` to `/Applications`. Install Microsoft's client at `/Applications/Windows App.app`. |
| Windows 10/11, x64 | [Windows v0.4.0](https://github.com/obcardinal/Windows-App-AutoLogin/releases/tag/v0.4.0) | Extract the ZIP and run `WindowsAppAutoLogin.exe`. Keep `WindowsAppAutoLoginUI.exe` in the same folder. Both executables are unsigned. |

1. Open AutoLogin. On macOS, grant it **Accessibility** under **System Settings → Privacy & Security** so it can read and fill the sign-in prompt.
2. In **Accounts**, click **Add Account**. Save the email that Windows App shows at sign-in and the password for that account. To add another account on macOS, click **+** in the table header.
3. If monitoring is paused, choose **Start Monitor**. Open the remote desktop. On Windows, keep its sign-in prompt in front. Enable **Settings → System → Open at Login** if you want AutoLogin to start with your computer.

On macOS, right-click the menu bar icon and choose **Check for Updates…** to get future releases. If you use v0.4.1 or earlier, install the latest macOS ZIP once to enable this option. When installing the ZIP over a copy named `WindowsAppAutoLogin.app`, quit the app and rename that copy to `Windows App AutoLogin.app` in Applications so Finder can replace it.

The Windows version also recognizes Microsoft Remote Desktop and the built-in Remote Desktop Connection client.

## Linked desktops and two-factor sign-in on macOS

### Open a desktop with a keyboard shortcut

In **Accounts**, edit the account and choose its desktop under **Connection → VM device**. Click **Record Shortcut**, then press a letter or number with Control, Option or Command. If the shortcut is already in use, choose another combination. Click **Save**.

While AutoLogin is running, press the shortcut from any app to open the linked desktop or bring its window forward. You can also record the shortcut first and choose the desktop later. To remove the shortcut, click **Clear**, then **Save**.

When a new remote desktop connects, AutoLogin closes the Windows App device list. Your desktop stays open, and you can reopen the list at any time. To keep the list open after every connection, turn off **Settings → Windows App → Close device list after connecting**.

### Open a desktop from an AI client

On macOS, ask a connected AI client to open a linked desktop by company name. For example, if the account is with the fictional company Contoso, ask “Open the Contoso VM.”

The client calls `open_vm` with the company name. AutoLogin looks for it in the email domain of each enabled account with a linked desktop. If one account matches, AutoLogin starts **Enter** in that same call. If several match, the client can show you the matching accounts and ask which to open. You can also ask “Which Windows App accounts can I open?” to see the list.

After accepting a launch, AutoLogin asks AI clients with desktop access to wait through two-factor sign-in and continue the task when the requested VM is unlocked. If the challenge closes, the client checks the VM. It reports a 2FA failure only after a confirmed denial or expiry while the VM is still signed out.

Keep AutoLogin running. On launch it registers its local MCP server for installed **Claude Code**, **Codex**, **Cursor**, **Hermes**, and **T3 Code** clients. Each integration is enabled by default. **Settings → Integrations** shows the clients AutoLogin found. Open this section after installing another client to connect it.

**T3 Code** uses the MCP profile of its local Codex, Claude Code, or Cursor provider. The T3 Code switch controls access from T3 chats independently of the standalone client. After a change, open a new chat or choose **Restart agent session** in T3 Code.

**Hermes** uses the active local Hermes Agent profile. On a fresh Mac, finish **Hermes Setup** and reopen **Integrations** so AutoLogin can register with the profile Hermes created. Start a new Hermes session to load its tools.

If the client asks you to enable the server or approve a tool call, use its built-in controls. For another client that accepts `mcpServers` JSON, click the copy icon beside **Local MCP server** in **Settings → Integrations**.

Clients can use `list_accounts` to show available accounts and `enter_account` to open a desktop by its selected account ID. Passwords and two-factor codes stay out of MCP responses. Turning off a client stops its tool calls, including from existing sessions. A shared profile keeps its registration while another enabled client needs it.

### Reconnect to a locked desktop

Choose a desktop under **Connection → VM device**. AutoLogin fills in **Remote PC** from the saved device or reads it from the open VM automatically. It also checks when you open an account that has a selected VM but no address. If the desktop is disconnected, connect it in Windows App and select it again. Reconnect uses this address to distinguish between accounts. With one account, the address is optional.

**Reconnect when locked** is on by default for linked desktops on macOS 14+. AutoLogin uses **Screen Recording** to check the individual VM window for the English Windows password screen. Monitor can check a window on the current Mac desktop even when another app covers it. Minimized windows and hidden apps are skipped. A full-screen VM must be in front.

The full guest desktop must fit in the VM window so Monitor can verify the sign-in form and the controls in the lower-right corner. It recognizes the Accessibility icon beside either the Power button or the English keyboard indicator (`ENG`). AutoLogin processes the image in memory on your Mac and discards it. After detecting a lock in a background window, AutoLogin brings the linked VM forward and checks the password screen again before closing and reopening it. Password entry takes place in Windows App's verified credential prompt.

While at least one active linked account uses this option, AutoLogin restores missing recognition models in the background, even when no desktop is open.

### Move the mouse in a linked VM

After choosing **VM device**, you can enable **Move mouse in VM** for that account. While Monitor is running, AutoLogin sends a small pointer movement to the identified VM window every four minutes without bringing it to the foreground or moving your Mac’s pointer. In a scrollable VM window, the movement stays inside the visible part of the guest desktop. The option is off by default.

AutoLogin remembers the window’s device while it stays open. If the window cannot be matched to the selected VM unambiguously, it sends no movement.

### Confirm a sign-in on your iPhone

In **Settings → 2FA → Devices → Connect iPhone…**, choose your unlocked phone and click **Connect iPhone**. If the list is empty, the pairing guide opens below the connection controls. To add another phone, expand **Pair another iPhone**.

AutoLogin verifies the Wi-Fi connection and prepares the sign-in helper if needed. Setup uses your saved Xcode signing account or the only available one. If you need to choose an account or enable Developer Mode or UI Automation on your iPhone, follow the setup screen.

Turn on **2FA → Use iPhone** for each participating account. AutoLogin enters the number from Windows App in Microsoft Authenticator. Complete Face ID on the phone if prompted. [iPhone setup and requirements](docs/iphone-authenticator.md#host-setup)

**Optional Telegram reminder.** Select **Settings → 2FA → Notifications → Link Telegram…** and tap **Start** in the bot chat. Only a matching two-factor request triggers a reminder, which can wake the phone if lock-screen notifications are enabled. The notification service sees when a reminder is requested and uses a link token to reach your chat. The request excludes your work email, password, sign-in number and screen contents.

## Development

Use Rust 1.93 or later. On macOS, `./script/build_and_run.sh` builds and opens the local app. On Windows, run `.\script\build_windows_dist.ps1 -Development` from a clean checkout in x64 Visual Studio Developer PowerShell. Run the Rust tests with `cargo test --locked`.

Independent open-source project. [MIT license](LICENSE)
