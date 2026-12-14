//! Data model. Field and constant names match the phone app's backup JSON (camelCase fields, SCREAMING_SNAKE enum names).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Computer,
    Node,
    Server,
    Virtual,
    Network,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Computer => "Computers",
            Self::Node => "Nodes",
            Self::Server => "Servers",
            Self::Virtual => "VMs and containers",
            Self::Network => "Network",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MachineKind {
    Desktop,
    Laptop,
    Proxmox,
    Truenas,
    RaspberryPi,
    HomeAssistant,
    Media,
    Vm,
    Container,
    Opnsense,
    Dns,
    #[default]
    #[serde(other)]
    Other,
}

impl MachineKind {
    pub const ALL: [MachineKind; 12] = [
        Self::Desktop, Self::Laptop, Self::Proxmox, Self::Truenas, Self::RaspberryPi, Self::HomeAssistant,
        Self::Media, Self::Vm, Self::Container, Self::Opnsense, Self::Dns, Self::Other,
    ];

    /// Name stored in the database (same as the phone's enum constant).
    pub fn name(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
    }

    pub fn from_name(n: &str) -> Self {
        serde_json::from_value(serde_json::Value::String(n.into())).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop", Self::Laptop => "Laptop", Self::Proxmox => "Proxmox", Self::Truenas => "TrueNAS",
            Self::RaspberryPi => "Raspberry Pi", Self::HomeAssistant => "Home Assistant", Self::Media => "Media server",
            Self::Vm => "VM", Self::Container => "Container", Self::Opnsense => "OPNsense", Self::Dns => "DNS / ad-block",
            Self::Other => "Other",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Proxmox => 8006,
            Self::Truenas | Self::Opnsense | Self::Other => 443,
            Self::HomeAssistant => 8123,
            Self::Media => 8096,
            Self::Dns => 80,
            _ => 22,
        }
    }

    fn default_scheme(self) -> &'static str {
        match self {
            Self::Proxmox | Self::Truenas | Self::Opnsense | Self::Other => "https",
            Self::HomeAssistant | Self::Media | Self::Dns => "http",
            _ => "",
        }
    }

    pub fn category(self) -> Category {
        match self {
            Self::Desktop | Self::Laptop => Category::Computer,
            Self::Proxmox => Category::Node,
            Self::Vm | Self::Container => Category::Virtual,
            Self::Opnsense | Self::Dns => Category::Network,
            _ => Category::Server,
        }
    }

    /// Web UI URL suggested for a new machine of this kind, or None.
    pub fn default_web_url(self, host: &str, port: u16) -> Option<String> {
        if host.trim().is_empty() {
            return None;
        }
        match port {
            443 => Some(format!("https://{host}")),
            80 => Some(format!("http://{host}")),
            _ if self.default_scheme().is_empty() => None,
            _ => Some(format!("{}://{host}:{port}", self.default_scheme())),
        }
    }
}

fn d_ssh_port() -> u16 { 22 }
fn d_one() -> i64 { 1 }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub host: String,
    #[serde(rename = "type", default)]
    pub kind: MachineKind,
    #[serde(default)]
    pub check_port: u16,
    #[serde(default)]
    pub web_url: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default = "d_ssh_port")]
    pub ssh_port: u16,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub alert: bool,
    #[serde(default)]
    pub specs: String,
    /// A `Connector` name, or blank. The token lives in the secret store, never here.
    #[serde(default)]
    pub connector: String,
    #[serde(default)]
    pub connector_url: String,
    #[serde(default)]
    pub term_user: String,
    #[serde(default)]
    pub actions: bool,
    #[serde(default)]
    pub alt_host: String,
    #[serde(default = "d_one")]
    pub homelab_id: i64,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            id: 0, name: String::new(), host: String::new(), kind: MachineKind::Other, check_port: 0, web_url: String::new(),
            sort_order: 0, mac: String::new(), ssh_user: String::new(), ssh_port: 22, parent_id: None, alert: false,
            specs: String::new(), connector: String::new(), connector_url: String::new(), term_user: String::new(),
            actions: false, alt_host: String::new(), homelab_id: 1,
        }
    }
}

impl Machine {
    pub fn can_wake(&self) -> bool { !self.mac.trim().is_empty() }
    pub fn can_suspend(&self) -> bool { self.can_wake() && !self.ssh_user.trim().is_empty() }
}

fn d_wol_port() -> u16 { 9 }
fn d_relay_user() -> String { "pulsewake".into() }
fn d_nic() -> String { "vmbr0".into() }
fn d_auto() -> String { "AUTO".into() }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Homelab {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    #[serde(default, rename = "wolBroadcast")]
    pub wol_broadcast: String,
    #[serde(default = "d_wol_port")]
    pub wol_port: u16,
    #[serde(default)]
    pub relay_host: String,
    #[serde(default = "d_relay_user", rename = "relaySshUser")]
    pub relay_user: String,
    #[serde(default = "d_ssh_port", rename = "relaySshPort")]
    pub relay_port: u16,
    #[serde(default = "d_nic")]
    pub relay_nic: String,
    #[serde(default = "d_auto")]
    pub wake_method: String,
    #[serde(default)]
    pub tile_server_id: i64,
}

impl Default for Homelab {
    fn default() -> Self {
        Self {
            id: 0, name: String::new(), wol_broadcast: String::new(), wol_port: 9, relay_host: String::new(),
            relay_user: "pulsewake".into(), relay_port: 22, relay_nic: "vmbr0".into(), wake_method: "AUTO".into(), tile_server_id: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_phone_backup_machine_with_unknown_type_and_missing_fields() {
        let m: Machine = serde_json::from_str(r#"{"id":4,"name":"X","host":"h","type":"FUTURE_KIND","checkPort":22,"extra":1}"#).unwrap();
        assert_eq!((m.kind, m.ssh_port, m.homelab_id, m.alert), (MachineKind::Other, 22, 1, false));
    }

    #[test]
    fn kind_names_match_phone_constants() {
        assert_eq!(MachineKind::RaspberryPi.name(), "RASPBERRY_PI");
        assert_eq!(MachineKind::from_name("HOME_ASSISTANT"), MachineKind::HomeAssistant);
        assert_eq!(MachineKind::ALL.len(), 12);
    }

    #[test]
    fn default_web_url_follows_phone_rules() {
        assert_eq!(MachineKind::Proxmox.default_web_url("10.0.0.2", 8006).as_deref(), Some("https://10.0.0.2:8006"));
        assert_eq!(MachineKind::Dns.default_web_url("h", 80).as_deref(), Some("http://h"));
        assert_eq!(MachineKind::Desktop.default_web_url("h", 22), None);
        assert_eq!(MachineKind::Proxmox.default_web_url(" ", 8006), None);
    }
}
