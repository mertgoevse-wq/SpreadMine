use serialport::SerialPortType;

fn main() {
    println!("Enumerating serial ports via serialport crate...");
    match serialport::available_ports() {
        Ok(ports) => {
            println!("Found {} ports:", ports.len());
            for port in ports {
                println!("- Port: {}", port.port_name);
                match port.port_type {
                    SerialPortType::UsbPort(info) => {
                        println!("  USB VID: 0x{:04x}", info.vid);
                        println!("  USB PID: 0x{:04x}", info.pid);
                        println!("  Serial Number: {:?}", info.serial_number);
                        println!("  Manufacturer: {:?}", info.manufacturer);
                        println!("  Product: {:?}", info.product);
                    }
                    SerialPortType::PciPort => println!("  Type: PCI"),
                    SerialPortType::BluetoothPort => println!("  Type: Bluetooth"),
                    SerialPortType::Unknown => println!("  Type: Unknown"),
                }
            }
        }
        Err(e) => {
            eprintln!("Error enumerating ports: {}", e);
        }
    }
}
