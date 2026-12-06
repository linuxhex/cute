#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetOS {
    MacOS,
    Linux,
    Windows,
    Web,
    Unknown(String),
}

impl TargetOS {
    pub fn current() -> Option<Self> {
        if cfg!(target_family = "wasm") {
            Some(TargetOS::Web)
        } else if cfg!(target_os = "macos") {
            Some(TargetOS::MacOS)
        } else if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            Some(TargetOS::Linux)
        } else if cfg!(target_os = "windows") {
            Some(TargetOS::Windows)
        } else {
            None
        }
    }

    pub fn name(&self) -> Option<String> {
        match self {
            TargetOS::MacOS => Some("MacOS".to_owned()),
            TargetOS::Linux => Some("Linux".to_owned()),
            TargetOS::Windows => Some("Windows".to_owned()),
            TargetOS::Web => Some("Web".to_owned()),
            _ => None,
        }
    }
}
