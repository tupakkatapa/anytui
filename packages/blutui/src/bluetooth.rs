use std::io::Write;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tuigreat::AppResult;

#[derive(Clone)]
pub struct Device {
    pub address: String,
    pub name: String,
    pub connected: bool,
    pub icon: String,
}

/// Lock a child-process slot, recovering from a poisoned mutex so a
/// panicked thread can never leak the child.
fn lock_child(slot: &Mutex<Option<Child>>) -> MutexGuard<'_, Option<Child>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Kill and reap the child held in `slot`, if any.
fn kill_child(slot: &Mutex<Option<Child>>) {
    if let Some(mut child) = lock_child(slot).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Run `bluetoothctl` with `args`, verifying both the exit status and the
/// output text (bluetoothctl exits 0 on many failures, so the text matters).
fn run_checked(args: &[&str]) -> Result<(), String> {
    let output = Command::new("bluetoothctl")
        .args(args)
        .output()
        .map_err(|e| format!("bluetoothctl: {e}"))?;
    check_output(&output, args)
}

fn check_output(output: &Output, args: &[&str]) -> Result<(), String> {
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if let Some(line) = combined
        .lines()
        .map(str::trim)
        .find(|l| l.contains("Failed") || l.contains("not available"))
    {
        return Err(line.to_string());
    }
    if !output.status.success() {
        let msg = combined.trim();
        if msg.is_empty() {
            return Err(format!("bluetoothctl {} failed", args.join(" ")));
        }
        return Err(msg.to_string());
    }
    Ok(())
}

pub fn get_controller_info() -> AppResult<(bool, String)> {
    let output = Command::new("bluetoothctl").args(["show"]).output()?;

    let out = String::from_utf8_lossy(&output.stdout);

    let powered = out
        .lines()
        .find(|l| l.contains("Powered:"))
        .is_some_and(|l| l.contains("yes"));

    let name = out
        .lines()
        .find(|l| l.contains("Name:"))
        .and_then(|l| l.split(':').nth(1))
        .map_or_else(|| "Unknown".to_string(), |s| s.trim().to_string());

    Ok((powered, name))
}

pub fn set_power(on: bool) -> Result<(), String> {
    let state = if on { "on" } else { "off" };
    run_checked(&["power", state])
}

pub fn get_paired_devices() -> AppResult<Vec<Device>> {
    // Use "devices Paired"
    let output = Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .output()?;

    let out = String::from_utf8_lossy(&output.stdout);

    // For paired devices, we do want the full info (connected status, icon)
    let mut devices = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.splitn(3, ' ').collect();
        if parts.len() >= 3 && parts[0] == "Device" {
            let address = parts[1].to_string();
            let name = parts[2].to_string();

            // Get device info only for paired devices
            let info = get_device_info(&address).unwrap_or((true, false, "device".to_string()));

            devices.push(Device {
                address,
                name,
                connected: info.1,
                icon: info.2,
            });
        }
    }

    Ok(devices)
}

pub fn get_available_devices() -> AppResult<Vec<Device>> {
    // First get paired device addresses to filter them out
    let paired_output = Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .output()?;
    let paired_out = String::from_utf8_lossy(&paired_output.stdout);
    let paired_addrs: std::collections::HashSet<String> = paired_out
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(3, ' ').collect();
            if parts.len() >= 2 && parts[0] == "Device" {
                Some(parts[1].to_string())
            } else {
                None
            }
        })
        .collect();

    // Get devices from bluetoothctl (this includes discovered devices)
    let output = Command::new("bluetoothctl").args(["devices"]).output()?;
    let out = String::from_utf8_lossy(&output.stdout);

    let mut seen_addrs = std::collections::HashSet::new();
    let mut devices: Vec<Device> = out
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(3, ' ').collect();
            if parts.len() >= 3 && parts[0] == "Device" {
                let address = parts[1].to_string();
                // Skip paired devices
                if paired_addrs.contains(&address) {
                    return None;
                }
                seen_addrs.insert(address.clone());
                let name = parts[2].to_string();
                Some(Device {
                    address,
                    name,
                    connected: false,
                    icon: "device".to_string(),
                })
            } else {
                None
            }
        })
        .collect();

    // Also try D-Bus to catch any devices bluetoothctl might have missed
    let dbus_devices = get_devices_from_dbus(&paired_addrs);
    for dev in dbus_devices {
        if !seen_addrs.contains(&dev.address) {
            devices.push(dev);
        }
    }

    Ok(devices)
}

fn get_devices_from_dbus(paired_addrs: &std::collections::HashSet<String>) -> Vec<Device> {
    // Use busctl to list all device objects under org.bluez
    let output = Command::new("busctl").args(["tree", "org.bluez"]).output();

    let Ok(out) = output else {
        return Vec::new();
    };

    if !out.status.success() {
        return Vec::new();
    }

    let tree_out = String::from_utf8_lossy(&out.stdout);
    let mut devices = Vec::new();

    for line in tree_out.lines() {
        // busctl tree output has lines like "├─/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX"
        // or "│ └─/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX"
        // We need to extract the path which starts with /
        let path = if let Some(idx) = line.find("/org/bluez") {
            &line[idx..]
        } else {
            continue;
        };

        // Device paths look like /org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF
        if path.contains("/dev_") {
            // Extract MAC address from path
            if let Some(dev_part) = path.split('/').next_back()
                && let Some(addr_part) = dev_part.strip_prefix("dev_")
            {
                let address = addr_part.replace('_', ":");

                // Skip paired devices
                if paired_addrs.contains(&address) {
                    continue;
                }

                // Get device name using busctl
                let name = get_device_name_dbus(path).unwrap_or_else(|| address.clone());

                devices.push(Device {
                    address,
                    name,
                    connected: false,
                    icon: "device".to_string(),
                });
            }
        }
    }

    devices
}

fn get_device_name_dbus(device_path: &str) -> Option<String> {
    let output = Command::new("busctl")
        .args([
            "get-property",
            "org.bluez",
            device_path,
            "org.bluez.Device1",
            "Alias",
        ])
        .output()
        .ok()?;

    let out = String::from_utf8_lossy(&output.stdout);
    // Output format: s "Device Name"
    out.split('"')
        .nth(1)
        .map(ToString::to_string)
        .filter(|s| !s.is_empty())
}

fn get_device_info(address: &str) -> AppResult<(bool, bool, String)> {
    let output = Command::new("bluetoothctl")
        .args(["info", address])
        .output()?;

    let out = String::from_utf8_lossy(&output.stdout);

    let paired = out
        .lines()
        .find(|l| l.contains("Paired:"))
        .is_some_and(|l| l.contains("yes"));

    let connected = out
        .lines()
        .find(|l| l.contains("Connected:"))
        .is_some_and(|l| l.contains("yes"));

    let icon = out
        .lines()
        .find(|l| l.contains("Icon:"))
        .and_then(|l| l.split(':').nth(1))
        .map_or_else(|| "device".to_string(), |s| s.trim().to_string());

    Ok((paired, connected, icon))
}

static SCAN_PROCESS: Mutex<Option<Child>> = Mutex::new(None);

pub fn scan(start: bool) {
    if start {
        // Replace any previous scanner instead of orphaning it
        kill_child(&SCAN_PROCESS);

        // Spawn interactive bluetoothctl that registers agent and keeps scanning
        // This process stays alive to maintain the D-Bus connection
        let child = Command::new("bluetoothctl")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();

        if let Ok(mut child) = child {
            if let Some(ref mut stdin) = child.stdin {
                let _ = writeln!(stdin, "agent on");
                let _ = writeln!(stdin, "default-agent");
                let _ = writeln!(stdin, "scan on");
            }
            *lock_child(&SCAN_PROCESS) = Some(child);
        }
    } else {
        // Stop scanning and kill background process
        let _ = Command::new("bluetoothctl").args(["scan", "off"]).output();
        kill_child(&SCAN_PROCESS);
    }
}

// Restart discovery to keep it active (bluez stops after timeout)
pub fn restart_discovery() {
    let needs_restart = {
        let mut guard = lock_child(&SCAN_PROCESS);
        if let Some(child) = guard.as_mut()
            && let Some(stdin) = child.stdin.as_mut()
        {
            writeln!(stdin, "scan on").is_err()
        } else {
            true
        }
    };

    if needs_restart {
        scan(false);
        scan(true);
    }
}

pub fn connect_device(address: &str) -> Result<(), String> {
    run_checked(&["connect", address])
}

pub fn disconnect_device(address: &str) -> Result<(), String> {
    run_checked(&["disconnect", address])
}

pub fn remove_device(address: &str) -> Result<(), String> {
    run_checked(&["remove", address])
}

/// Kill and reap every background child (scan + pairing agent). Safe to
/// call multiple times; used on quit and after the UI loop returns.
pub fn cleanup() {
    if lock_child(&SCAN_PROCESS).is_some() {
        let _ = Command::new("bluetoothctl").args(["scan", "off"]).output();
    }
    kill_child(&SCAN_PROCESS);
    cancel_pairing();
}

static PAIR_PROCESS: Mutex<Option<Child>> = Mutex::new(None);
/// Accumulated pairing-agent stdout across ticks; a passkey line split
/// over two reads is reassembled here instead of being lost.
static PAIR_BUFFER: Mutex<String> = Mutex::new(String::new());

/// What the pairing agent reported since the last poll.
#[derive(Debug)]
pub enum PairEvent {
    /// The agent asks to confirm this passkey.
    PasskeyRequest(String),
    /// Pairing completed successfully.
    Success,
    /// Pairing failed; message is the reported reason.
    Failed(String),
    /// Nothing new yet.
    None,
}

/// Start pairing process - returns immediately.
/// Poll `poll_pairing()` each tick to drive the state machine.
pub fn start_pairing(address: &str) -> AppResult<()> {
    // Kill any existing pairing process and stale output
    cancel_pairing();

    // Start interactive bluetoothctl for pairing with agent
    let mut child = Command::new("bluetoothctl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    // Send commands to set up agent and pair
    if let Some(ref mut stdin) = child.stdin {
        let _ = writeln!(stdin, "agent on");
        let _ = writeln!(stdin, "default-agent");
        let _ = writeln!(stdin, "pair {address}");
    }

    *lock_child(&PAIR_PROCESS) = Some(child);
    Ok(())
}

/// Kill and reap the pairing agent and drop any buffered output.
pub fn cancel_pairing() {
    kill_child(&PAIR_PROCESS);
    PAIR_BUFFER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Drive the pairing state machine: drain agent stdout into the persistent
/// buffer, then report the first significant event found in it.
pub fn poll_pairing() -> PairEvent {
    read_pair_stdout();

    match scan_pair_buffer() {
        PairEvent::Success => {
            cancel_pairing();
            PairEvent::Success
        }
        PairEvent::Failed(msg) => {
            cancel_pairing();
            PairEvent::Failed(msg)
        }
        PairEvent::PasskeyRequest(pin) => {
            // Consume the buffer so the prompt is not re-raised next tick
            PAIR_BUFFER
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            PairEvent::PasskeyRequest(pin)
        }
        PairEvent::None => {
            if pair_child_exited() {
                cancel_pairing();
                PairEvent::Failed("bluetoothctl exited unexpectedly".to_string())
            } else {
                PairEvent::None
            }
        }
    }
}

/// Confirm or reject the pending passkey. On accept the agent stays alive
/// until `poll_pairing()` sees success/failure (or the caller times out).
pub fn confirm_passkey(accept: bool) {
    {
        let mut guard = lock_child(&PAIR_PROCESS);
        if let Some(child) = guard.as_mut()
            && let Some(stdin) = child.stdin.as_mut()
        {
            let reply = if accept { "yes" } else { "no" };
            let _ = writeln!(stdin, "{reply}");
        }
    }

    if !accept {
        cancel_pairing();
    }
}

/// Non-blocking drain of the pairing agent's stdout into `PAIR_BUFFER`.
fn read_pair_stdout() {
    use std::io::Read;

    let mut guard = lock_child(&PAIR_PROCESS);
    let Some(child) = guard.as_mut() else { return };
    let Some(stdout) = child.stdout.as_mut() else {
        return;
    };

    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let fd = stdout.as_raw_fd();
        // SAFETY: fcntl on a valid fd owned by the live child handle
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags != -1 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }

    let mut chunk = [0u8; 4096];
    let mut buffer = PAIR_BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
    while let Ok(n) = stdout.read(&mut chunk) {
        if n == 0 {
            break;
        }
        buffer.push_str(&tuigreat::strip_ansi(&String::from_utf8_lossy(&chunk[..n])));
    }
}

/// Scan the accumulated agent output for terminal events or a passkey prompt.
fn scan_pair_buffer() -> PairEvent {
    let buffer = PAIR_BUFFER.lock().unwrap_or_else(PoisonError::into_inner);

    if buffer.contains("Pairing successful") {
        return PairEvent::Success;
    }

    if let Some(line) = buffer
        .lines()
        .map(str::trim)
        .find(|l| l.contains("Failed to pair") || l.contains("not available"))
    {
        return PairEvent::Failed(line.to_string());
    }

    for line in buffer.lines() {
        if (line.contains("Confirm passkey")
            || line.contains("confirm passkey")
            || line.contains("Passkey:"))
            && let Some(pin) = line
                .split_whitespace()
                .find(|s| s.len() == 6 && s.chars().all(|c| c.is_ascii_digit()))
        {
            return PairEvent::PasskeyRequest(pin.to_string());
        }
    }

    PairEvent::None
}

/// True when a pairing child exists but has already exited.
fn pair_child_exited() -> bool {
    lock_child(&PAIR_PROCESS)
        .as_mut()
        .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
}
