use std::time::{Duration, Instant};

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

    println!(
        "Setting DTR=0, RTS=0 on {} and listening for 10 seconds...",
        port_name
    );
    let _ = port.write_data_terminal_ready(false);
    let _ = port.write_request_to_send(false);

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
