use std::time::{Duration, Instant};

fn test_pin_states(port_name: &str) {
    println!("Testing pin states on {}...", port_name);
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

    // Test combinations
    let configs = [
        ("DTR=1, RTS=1", true, true),
        ("DTR=1, RTS=0", true, false),
        ("DTR=0, RTS=1", false, true),
        ("DTR=0, RTS=0", false, false),
    ];

    for (label, dtr, rts) in configs {
        println!("Setting {}...", label);
        let _ = port.write_data_terminal_ready(dtr);
        let _ = port.write_request_to_send(rts);
        std::thread::sleep(Duration::from_millis(200));

        let start = Instant::now();
        let mut buf = [0u8; 256];
        let mut received = 0;
        while start.elapsed() < Duration::from_millis(1500) {
            if let Ok(n) = port.read(&mut buf) {
                if n > 0 {
                    received += n;
                    let text = String::from_utf8_lossy(&buf[..n]);
                    println!("[RECV {}]: {:?} (hex: {:02x?})", label, text, &buf[..n]);
                }
            }
        }
        if received == 0 {
            println!("[{}] No bytes received.", label);
        }
    }
}

fn main() {
    test_pin_states("COM5");
    test_pin_states("COM6");
}
