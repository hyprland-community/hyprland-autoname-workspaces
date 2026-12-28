use hyprland::data::Client;
use hyprland::shared::Address;
use serde_json::Value;
use std::env;
use std::error::Error;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// Returns the clients that are on a numbered workspace.
///
/// Since 0.57, Hyprland leaves out the workspace id of clients on special and
/// named workspaces. `Clients::get()` requires that id, so a single such client
/// makes it fail for all of them.
pub fn get_clients() -> Result<Vec<Client>, Box<dyn Error>> {
    let response = request(&socket_path()?, "j/clients")?;
    Ok(parse_clients(&response)?)
}

fn parse_clients(json: &str) -> serde_json::Result<Vec<Client>> {
    serde_json::from_str::<Vec<Value>>(json)?
        .into_iter()
        .filter(|client| client["workspace"]["id"].is_i64())
        .map(|mut client| {
            clamp_to_i16(&mut client, "at");
            clamp_to_i16(&mut client, "size");
            serde_json::from_value(client)
        })
        .collect()
}

/// hyprland-rs reads positions and sizes as `i16`, but with a scrolling layout
/// a window can be further away. It only has to stay the last one in order.
fn clamp_to_i16(client: &mut Value, field: &str) {
    let values = client.get_mut(field).and_then(Value::as_array_mut);
    for value in values.into_iter().flatten() {
        if let Some(number) = value.as_i64() {
            *value = number.clamp(i16::MIN.into(), i16::MAX.into()).into();
        }
    }
}

/// Returns the address of the active window, if any.
///
/// `Client::get_active()` fails on the same windows as `Clients::get()`.
pub fn get_active_address() -> Option<Address> {
    let response = request(&socket_path().ok()?, "j/activewindow").ok()?;
    let client: Value = serde_json::from_str(&response).ok()?;
    Some(Address::new(client["address"].as_str()?))
}

fn request(socket: &Path, command: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(command.as_bytes())?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

// Same lookup as hyprland-rs, which doesn't expose it.
fn socket_path() -> Result<PathBuf, env::VarError> {
    let runtime_dir = env::var("XDG_RUNTIME_DIR")
        .or_else(|_| env::var("UID").map(|uid| format!("/run/user/{uid}")))?;
    let instance = env::var("HYPRLAND_INSTANCE_SIGNATURE")?;
    Ok(PathBuf::from(runtime_dir)
        .join("hypr")
        .join(instance)
        .join(".socket.sock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client as Hyprland 0.57.2 prints it, with the given workspace.
    fn client(class: &str, workspace: &str) -> String {
        r#"{
    "address": "0x5581e2a4b6c0",
    "mapped": true,
    "hidden": false,
    "visible": true,
    "acceptsInput": true,
    "at": [22, 62],
    "size": [1876, 996],
    "workspace": WORKSPACE,
    "floating": false,
    "monitor": 0,
    "class": "CLASS",
    "title": "~",
    "initialClass": "CLASS",
    "initialTitle": "~",
    "pid": 4242,
    "xwayland": false,
    "pinned": false,
    "pinFullscreened": false,
    "fullscreen": 0,
    "fullscreenClient": 0,
    "fullscreenHandler": "default",
    "allowedOverFullscreen": false,
    "grouped": [],
    "tags": [],
    "swallowing": "0x0",
    "focusHistoryID": 0,
    "inhibitingIdle": false,
    "xdgTag": "",
    "xdgDescription": "",
    "contentType": "none",
    "tearingHint": false,
    "stableId": "18000001"
}"#
        .replace("WORKSPACE", workspace)
        .replace("CLASS", class)
    }

    const NUMBERED: &str = r#"{ "address": "2", "id": 2, "type": "normal", "name": "2: term" }"#;
    const SPECIAL: &str =
        r#"{ "address": "special:magic", "type": "special", "name": "special:magic" }"#;
    const NAMED: &str = r#"{ "address": "web", "type": "normal", "name": "web" }"#;

    fn classes(clients: &[Client]) -> Vec<&str> {
        clients.iter().map(|client| client.class.as_str()).collect()
    }

    #[test]
    fn clients_on_unnumbered_workspaces_are_skipped() {
        let json = format!(
            "[{},{},{}]",
            client("scratchpad", SPECIAL),
            client("kitty", NUMBERED),
            client("firefox", NAMED)
        );

        // Why this module exists. If this starts to fail, hyprland-rs can
        // read these clients and `Clients::get()` is enough again.
        assert!(serde_json::from_str::<Vec<Client>>(&json).is_err());

        let clients = parse_clients(&json).unwrap();
        assert_eq!(classes(&clients), ["kitty"]);
        assert_eq!(clients[0].workspace.id, 2);
    }

    #[test]
    fn clients_with_an_id_are_kept_as_before() {
        // Up to 0.56, special and named workspaces have negative ids.
        let json = format!(
            "[{},{}]",
            client("scratchpad", r#"{ "id": -98, "name": "special:magic" }"#),
            client("kitty", r#"{ "id": 1, "name": "1" }"#)
        );
        let clients = parse_clients(&json).unwrap();
        assert_eq!(classes(&clients), ["scratchpad", "kitty"]);
        assert_eq!(clients[0].workspace.id, -98);
    }

    #[test]
    fn far_away_clients_are_kept() {
        let json = format!(
            "[{},{}]",
            client("far", NUMBERED).replace("[22, 62]", "[40000, -40000]"),
            client("near", NUMBERED)
        );
        let clients = parse_clients(&json).unwrap();
        assert_eq!(classes(&clients), ["far", "near"]);
        assert_eq!(clients[0].at, (i16::MAX, i16::MIN));
        assert_eq!(clients[1].at, (22, 62));
    }

    #[test]
    fn invalid_client_data_is_an_error() {
        assert!(parse_clients("unknown request").is_err());
        assert!(parse_clients(r#"[{ "workspace": { "id": 1 } }]"#).is_err());
    }
}
