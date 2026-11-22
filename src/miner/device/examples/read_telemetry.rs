use spreadmine_device::parser::{LogLineBuffer, NerdMinerParser};
use std::time::{Duration, Instant};

fn test_read(port_name: &str, baud_rate: u32) {
    println!("--- Testing {} at {} baud ---", port_name, baud_rate);
    let port_res = serialport::new(port_name, baud_rate)
        .timeout(Duration::from_millis(100))
        .open();

    let mut port = match port_res {
        Ok(p) => p,
        Err(e) => {
            println!("Failed to open {}: {}", port_name, e);
            return;
        }
    };

    // Ensure DTR and RTS are cleared so ESP32-C3 runs application firmware instead of reset/bootloader
    let _ = port.write_data_terminal_ready(false);
    let _ = port.write_request_to_send(false);

    let mut buffer = LogLineBuffer::new();
    let start = Instant::now();
    let mut buf = [0u8; 1024];
    let mut lines_count = 0;

    println!("Listening on {} for 5 seconds...", port_name);
    while start.elapsed() < Duration::from_secs(5) {
        match port.read(&mut buf) {
            Ok(n) if n > 0 => {
                let lines = buffer.push_bytes(&buf[..n]);
                for line in lines {
                    lines_count += 1;
                    let event = NerdMinerParser::parse_line(&line);
                    println!("[{}] Event: {:?}", port_name, event);
                }
            }
            Ok(_) => {}
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => {
                println!("Read error on {}: {}", port_name, e);
                break;
            }
        }
    }
    println!(
        "Finished listening on {}. Received {} lines.",
        port_name, lines_count
    );
}

fn main() {
    test_read("COM5", 115200);
    test_read("COM6", 115200);
}
