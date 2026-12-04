pub const TARGET_APP_NAME: &str = "Windows App";

#[derive(Debug, Clone)]
pub struct Config {
    pub macos_app_name: String,
    #[cfg(target_os = "macos")]
    pub require_password_prompt_focus: bool,
}
