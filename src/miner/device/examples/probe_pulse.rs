use std::time::{Duration, Instant};

fn reset_esp32_c3(port: &mut Box<dyn serialport::SerialPort>) {
    // Standard ESP32 auto-reset pulse:
    // 1. Pull RTS low (active) / EN low to reset
    // 2. Release RTS / EN
    let _ = port.write_request_to_send(true);
    let _ = port.write_data_terminal_ready(false);
    std::thread::sleep(Duration::from_millis(100));

    let _ = port.write_request_to_send(false);
    let _ = port.write_data_terminal_ready(false);
    std::thread::sleep(Duration::from_millis(50));
}

fn main() {
    let port_name = "COM6";
    println!("Opening {}...", port_name);
    let mut port = match serialport::new(port_name, 115200)
        .timeout(Duration::from_millis(100))
        .open()
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to open {}: {}", port_name, e);
            return;
        }
    };

    println!("Resetting {}...", port_name);
    reset_esp32_c3(&mut port);

    println!("Listening on {} for 10 seconds...", port_name);
    let start = Instant::now();
    let mut buf = [0u8; 1024];
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(n) = port.read(&mut buf) {
            if n > 0 {
                let text = String::from_utf8_lossy(&buf[..n]);
                print!("{}", text);
            }
        }
    }
    println!("\n--- Done ---");
}
