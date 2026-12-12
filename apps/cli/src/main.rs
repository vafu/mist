use std::env;
use std::error::Error;
use std::io;

use futures_util::StreamExt;
use mist_linux::MistProxy;
use qrcode::QrCode;
use qrcode::render::unicode;
use zbus::Connection;

mod output;

use output::{CapabilityOutput, DeviceOutput, PairOutput, StatusOutput, WatchEvent};

const USAGE: &str = "Usage:
  mist [--json] <command> [args]
  mist status
  mist devices
  mist capabilities
  mist capability-local <capability> <on|off>
  mist capability-peer <endpoint-id> <capability> <outbound|inbound> <on|off>
  mist pair | pair-cancel
  mist select|unselect <endpoint-id>
  mist connect|disconnect|forget <endpoint-id>
  mist notify <title> [body] [--targets <id,...>]
  mist clipboard <text> [--targets <id,...>]
  mist clipboard-file <path> [mime-type] [--targets <id,...>]
  mist share <path> [--targets <id,...>]
  mist watch
  mist shutdown";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("mist: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1).collect::<Vec<_>>();
    let json = take_json_flag(&mut arguments);
    let connection = Connection::session().await?;
    let mist = MistProxy::new(&connection).await?;
    let mut arguments = arguments.into_iter();
    match arguments.next().as_deref() {
        Some("status") if arguments.next().is_none() => status(&mist, json).await?,
        Some("devices") if arguments.next().is_none() => devices(&mist, json).await?,
        Some("capabilities") if arguments.next().is_none() => {
            capabilities(&mist, json).await?;
        }
        Some("capability-local") => capability_local(&mist, arguments).await?,
        Some("capability-peer") => capability_peer(&mist, arguments).await?,
        Some("pair") if arguments.next().is_none() => pair(&mist, json).await?,
        Some("pair-cancel") if arguments.next().is_none() => mist.cancel_pairing().await?,
        Some("select") => select(&mist, arguments, true).await?,
        Some("unselect") => select(&mist, arguments, false).await?,
        Some("connect") => device_command(&mist, arguments, true).await?,
        Some("disconnect") => device_command(&mist, arguments, false).await?,
        Some("forget") => forget(&mist, arguments).await?,
        Some("notify") => notify(&mist, arguments).await?,
        Some("clipboard") => clipboard(&mist, arguments).await?,
        Some("clipboard-file") => clipboard_file(&mist, arguments).await?,
        Some("share") => share_file(&mist, arguments).await?,
        Some("watch") if arguments.next().is_none() => watch(&mist, json).await?,
        Some("shutdown") if arguments.next().is_none() => mist.shutdown().await?,
        _ => eprintln!("{USAGE}"),
    }
    Ok(())
}

async fn status(proxy: &MistProxy<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    let status = StatusOutput {
        endpoint_id: proxy.endpoint_id().await?,
        connected: proxy.connected().await?,
        devices: proxy.devices().await?.len(),
    };
    if json {
        print_json(&status)?;
    } else {
        println!("endpoint: {}", status.endpoint_id);
        println!("connected: {}", status.connected);
        println!("devices: {}", status.devices);
    }
    Ok(())
}

async fn devices(proxy: &MistProxy<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    let devices = proxy
        .devices()
        .await?
        .iter()
        .map(DeviceOutput::from)
        .collect::<Vec<_>>();
    if json {
        print_json(&devices)?;
        return Ok(());
    }
    if devices.is_empty() {
        println!("No paired devices");
        return Ok(());
    }
    for device in devices {
        print_device(&device);
    }
    Ok(())
}

async fn capabilities(proxy: &MistProxy<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    let rows = proxy
        .capabilities()
        .await?
        .iter()
        .map(CapabilityOutput::from)
        .collect::<Vec<_>>();
    if json {
        print_json(&rows)?;
        return Ok(());
    }
    for row in rows {
        let scope = if row.endpoint_id.is_empty() {
            "local"
        } else {
            &row.endpoint_id
        };
        println!(
            "{scope} {}: outbound={} inbound={} peer_outbound={} peer_inbound={}",
            row.capability, row.outbound, row.inbound, row.peer_outbound, row.peer_inbound
        );
    }
    Ok(())
}

async fn capability_local(
    proxy: &MistProxy<'_>,
    mut arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let capability = arguments
        .next()
        .ok_or_else(|| invalid_input("missing capability"))?;
    let state = arguments
        .next()
        .ok_or_else(|| invalid_input("missing on|off"))?;
    if arguments.next().is_some() {
        return Err(invalid_input("too many arguments").into());
    }
    let enabled = parse_enabled(&state)?;
    proxy.set_local_capability(&capability, enabled).await?;
    Ok(())
}

async fn capability_peer(
    proxy: &MistProxy<'_>,
    mut arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let endpoint_id = arguments
        .next()
        .ok_or_else(|| invalid_input("missing device endpoint ID"))?;
    let capability = arguments
        .next()
        .ok_or_else(|| invalid_input("missing capability"))?;
    let direction = arguments
        .next()
        .ok_or_else(|| invalid_input("missing outbound|inbound"))?;
    let state = arguments
        .next()
        .ok_or_else(|| invalid_input("missing on|off"))?;
    if arguments.next().is_some() {
        return Err(invalid_input("too many arguments").into());
    }
    let enabled = parse_enabled(&state)?;
    proxy
        .set_peer_capability(&endpoint_id, &capability, &direction, enabled)
        .await?;
    Ok(())
}

fn parse_enabled(value: &str) -> Result<bool, io::Error> {
    match value {
        "on" | "enabled" | "true" | "1" => Ok(true),
        "off" | "disabled" | "false" | "0" => Ok(false),
        _ => Err(invalid_input("expected on or off")),
    }
}

async fn pair(proxy: &MistProxy<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    let offer = proxy.start_pairing().await?;
    if json {
        print_json(&PairOutput {
            offer: offer.clone(),
        })?;
        return Ok(());
    }
    match QrCode::new(offer.as_bytes()) {
        Ok(code) => {
            let image = code
                .render::<unicode::Dense1x2>()
                .dark_color(unicode::Dense1x2::Light)
                .light_color(unicode::Dense1x2::Dark)
                .build();
            println!("Scan to pair:\n{image}");
        }
        Err(error) => eprintln!("could not render pairing QR code: {error}"),
    }
    println!("pairing offer: {offer}");
    println!("mistd is waiting for the peer in the background");
    Ok(())
}

async fn select(
    proxy: &MistProxy<'_>,
    mut arguments: impl Iterator<Item = String>,
    selected: bool,
) -> Result<(), Box<dyn Error>> {
    let endpoint_id = one_argument(&mut arguments, "device endpoint ID")?;
    proxy.select_device(&endpoint_id, selected).await?;
    Ok(())
}

async fn device_command(
    proxy: &MistProxy<'_>,
    mut arguments: impl Iterator<Item = String>,
    connect: bool,
) -> Result<(), Box<dyn Error>> {
    let endpoint_id = one_argument(&mut arguments, "device endpoint ID")?;
    if connect {
        proxy.connect_device(&endpoint_id).await?;
    } else {
        proxy.disconnect_device(&endpoint_id).await?;
    }
    Ok(())
}

async fn forget(
    proxy: &MistProxy<'_>,
    mut arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let endpoint_id = one_argument(&mut arguments, "device endpoint ID")?;
    proxy.forget_device(&endpoint_id).await?;
    Ok(())
}

async fn notify(
    proxy: &MistProxy<'_>,
    arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let (mut arguments, targets) = split_options(arguments.collect())?;
    let title = arguments
        .first()
        .cloned()
        .ok_or_else(|| invalid_input("notify requires a title"))?;
    let mut rest = arguments.split_off(1);
    let mut image_path = String::new();
    if let Some(index) = rest.iter().position(|argument| argument == "--image")
        && index + 1 < rest.len()
    {
        image_path = rest.remove(index + 1);
        rest.remove(index);
    }
    let body = rest.join(" ");
    proxy
        .push_notification(&title, &body, &image_path, targets)
        .await?;
    Ok(())
}

async fn clipboard(
    proxy: &MistProxy<'_>,
    arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let (arguments, targets) = split_options(arguments.collect())?;
    let text = arguments
        .first()
        .cloned()
        .ok_or_else(|| invalid_input("clipboard requires text"))?;
    proxy.push_clipboard_text(&text, targets).await?;
    Ok(())
}

async fn clipboard_file(
    proxy: &MistProxy<'_>,
    arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let (arguments, targets) = split_options(arguments.collect())?;
    let path = arguments
        .first()
        .cloned()
        .ok_or_else(|| invalid_input("clipboard-file requires a path"))?;
    let mime_type = arguments
        .get(1)
        .cloned()
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    proxy
        .push_clipboard_blob(&path, &mime_type, targets)
        .await?;
    Ok(())
}

async fn share_file(
    proxy: &MistProxy<'_>,
    arguments: impl Iterator<Item = String>,
) -> Result<(), Box<dyn Error>> {
    let (arguments, targets) = split_options(arguments.collect())?;
    let path = arguments
        .first()
        .cloned()
        .ok_or_else(|| invalid_input("share requires a path"))?;
    proxy.share_file(&path, targets).await?;
    Ok(())
}

/// Splits `--targets=a,b` / `--targets a,b` options from positional arguments.
fn split_options(arguments: Vec<String>) -> Result<(Vec<String>, Vec<String>), io::Error> {
    let mut positional = Vec::new();
    let mut targets = Vec::new();
    let mut remaining = arguments.into_iter();
    while let Some(argument) = remaining.next() {
        if let Some(value) = argument.strip_prefix("--targets=") {
            targets.extend(split_targets(value));
        } else if argument == "--targets" {
            let value = remaining
                .next()
                .ok_or_else(|| invalid_input("--targets requires an endpoint ID list"))?;
            targets.extend(split_targets(&value));
        } else {
            positional.push(argument);
        }
    }
    Ok((positional, targets))
}

fn split_targets(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split(',')
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .map(str::to_owned)
}

async fn watch(proxy: &MistProxy<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    let mut device_changes = proxy.receive_device_changed().await?;
    let mut notifications = proxy.receive_notification_received().await?;
    let mut pairing_failures = proxy.receive_pairing_failed().await?;
    let mut clipboard = proxy.receive_clipboard_received().await?;
    loop {
        tokio::select! {
            Some(signal) = device_changes.next() => {
                let args = signal.args()?;
                if json {
                    print_json_line(&WatchEvent::DeviceChanged {
                        endpoint_id: args.endpoint_id().to_string(),
                    })?;
                } else {
                    println!("device changed: {}", args.endpoint_id());
                }
            }
            Some(signal) = notifications.next() => {
                let args = signal.args()?;
                if json {
                    print_json_line(&WatchEvent::Notification {
                        endpoint_id: args.endpoint_id().to_string(),
                        application: args.application().to_string(),
                        title: args.title().to_string(),
                        body: args.body().to_string(),
                    })?;
                } else {
                    println!("notification from {}: {} — {}", args.endpoint_id(), args.title(), args.body());
                }
            }
            Some(signal) = clipboard.next() => {
                let args = signal.args()?;
                if json {
                    print_json_line(&WatchEvent::Clipboard {
                        endpoint_id: args.endpoint_id().to_string(),
                        mime_type: args.mime_type().to_string(),
                        text: args.text().to_string(),
                        path: args.path().to_string(),
                    })?;
                } else if args.mime_type().starts_with("text/") {
                    println!("clipboard from {}: {}", args.endpoint_id(), args.text());
                } else {
                    println!(
                        "clipboard from {}: {} ({})",
                        args.endpoint_id(),
                        args.mime_type(),
                        args.path(),
                    );
                }
            }
            Some(signal) = pairing_failures.next() => {
                let args = signal.args()?;
                if json {
                    print_json_line(&WatchEvent::PairingFailed {
                        reason: args.reason().to_string(),
                    })?;
                } else {
                    eprintln!("pairing failed: {}", args.reason());
                }
            }
            else => return Ok(()),
        }
    }
}

fn print_device(device: &DeviceOutput) {
    let DeviceOutput {
        endpoint_id,
        display_name,
        device_class,
        platform,
        status,
        transport,
        selected,
    } = device;
    println!(
        "{display_name}\n  id: {endpoint_id}\n  {device_class}/{platform} · {status} via {transport} · selected={selected}"
    );
}

fn take_json_flag(arguments: &mut Vec<String>) -> bool {
    let before = arguments.len();
    arguments.retain(|argument| argument != "--json");
    before != arguments.len()
}

fn print_json(value: &impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_json_line(value: &impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}

fn one_argument(
    arguments: &mut impl Iterator<Item = String>,
    name: &str,
) -> Result<String, io::Error> {
    let value = arguments
        .next()
        .ok_or_else(|| invalid_input(format!("missing {name}")))?;
    if arguments.next().is_some() {
        return Err(invalid_input("too many arguments"));
    }
    Ok(value)
}

fn invalid_input(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

#[cfg(test)]
mod test {
    use super::{parse_enabled, split_options, take_json_flag};

    #[test]
    fn targets_accept_comma_separated_and_repeated_forms() {
        let (positional, targets) = split_options(vec![
            "--targets".to_owned(),
            "a,b".to_owned(),
            "body".to_owned(),
            "--targets=c".to_owned(),
        ])
        .unwrap();
        assert_eq!(positional, vec!["body".to_owned()]);
        assert_eq!(
            targets,
            vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]
        );
    }

    #[test]
    fn no_targets_means_selected_devices() {
        let (positional, targets) = split_options(vec!["hello".to_owned()]).unwrap();
        assert_eq!(positional, vec!["hello".to_owned()]);
        assert!(targets.is_empty());
    }

    #[test]
    fn json_flag_is_removed_from_positional_arguments() {
        let mut arguments = vec!["devices".to_owned(), "--json".to_owned()];
        assert!(take_json_flag(&mut arguments));
        assert_eq!(arguments, vec!["devices".to_owned()]);
    }

    #[test]
    fn capability_toggle_accepts_common_spellings() {
        assert!(parse_enabled("on").unwrap());
        assert!(parse_enabled("enabled").unwrap());
        assert!(!parse_enabled("off").unwrap());
        assert!(!parse_enabled("disabled").unwrap());
        assert!(parse_enabled("maybe").is_err());
    }
}
