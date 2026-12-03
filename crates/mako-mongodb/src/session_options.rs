//! Startup options for the logical session cache. Handshake negotiation is
//! enabled separately once the remaining lifecycle contracts are implemented.
use std::time::Duration;

#[derive(Clone)]
pub struct Options {
    pub enable_test_commands: bool,
    pub disable_refresh: bool,
    pub refresh_interval: Duration,
    pub timeout_minutes: i32,
    pub maximum: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            enable_test_commands: false,
            disable_refresh: false,
            refresh_interval: Duration::from_millis(300_000),
            timeout_minutes: 30,
            maximum: 1_000_000,
        }
    }
}
impl Options {
    pub fn set_parameter(&mut self, parameter: &str) -> Result<(), String> {
        let (name, value) = parameter
            .split_once('=')
            .ok_or("--setParameter requires name=value")?;
        let boolean = || match value {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(format!("{name} must be boolean")),
        };
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{name} must be a nonnegative integer"))
        };
        match name {
            "enableTestCommands" => self.enable_test_commands = boolean()?,
            "disableLogicalSessionCacheRefresh" => self.disable_refresh = boolean()?,
            "logicalSessionRefreshMillis" => {
                let millis = number()?;
                if millis == 0 || millis > i32::MAX as u64 {
                    return Err(format!("{name} is out of range"));
                }
                self.refresh_interval = Duration::from_millis(millis);
            }
            "localLogicalSessionTimeoutMinutes" => {
                let minutes = number()?;
                if minutes > (i32::MAX / 60) as u64 {
                    return Err(format!("{name} is out of range"));
                }
                self.timeout_minutes = minutes as i32;
            }
            "maxSessions" => {
                let count = number()?;
                if count > i32::MAX as u64 {
                    return Err(format!("{name} is out of range"));
                }
                self.maximum = count as usize;
            }
            _ => return Err(format!("unsupported startup parameter {name}")),
        }
        Ok(())
    }
}
