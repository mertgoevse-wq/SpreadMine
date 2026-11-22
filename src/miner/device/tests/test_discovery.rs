use serialport::{SerialPortInfo, SerialPortType, UsbPortInfo};
use spreadmine_device::discovery::{DeviceDiscovery, WorkerRole};

#[test]
fn test_role_assignment_worker_a() {
    assert_eq!(
        DeviceDiscovery::assign_role("98:C3:77:46:10:60"),
        WorkerRole::WorkerA
    );
    // Case-insensitivity check
    assert_eq!(
        DeviceDiscovery::assign_role("98:c3:77:46:10:60"),
        WorkerRole::WorkerA
    );
}

#[test]
fn test_role_assignment_worker_b() {
    assert_eq!(
        DeviceDiscovery::assign_role("98:C3:77:45:B3:C0"),
        WorkerRole::WorkerB
    );
    // Case-insensitivity check
    assert_eq!(
        DeviceDiscovery::assign_role("98:c3:77:45:b3:c0"),
        WorkerRole::WorkerB
    );
}

#[test]
fn test_role_assignment_unknown() {
    assert_eq!(
        DeviceDiscovery::assign_role("11:22:33:44:55:66"),
        WorkerRole::Unknown
    );
    assert_eq!(DeviceDiscovery::assign_role(""), WorkerRole::Unknown);
}

#[test]
fn test_is_esp32_device() {
    // Built-in USB-Serial/JTAG on ESP32-C3
    assert!(DeviceDiscovery::is_esp32_device(0x303a, 0x1001));
    // Standard ESP32 CP210x or CH340 / CH9102 UART bridges
    assert!(DeviceDiscovery::is_esp32_device(0x10c4, 0xea60));
    assert!(DeviceDiscovery::is_esp32_device(0x1a86, 0x7523));
    assert!(DeviceDiscovery::is_esp32_device(0x1a86, 0x55d4));

    // Arbitrary other USB devices
    assert!(!DeviceDiscovery::is_esp32_device(0x046d, 0xc52b)); // Logitech
    assert!(!DeviceDiscovery::is_esp32_device(0x8086, 0x1234)); // Intel
}

#[test]
fn test_parse_port_info_esp32_c3_worker_a() {
    let port = SerialPortInfo {
        port_name: "COM5".to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid: 0x303a,
            pid: 0x1001,
            serial_number: Some("98:C3:77:46:10:60".to_string()),
            manufacturer: Some("Microsoft".to_string()),
            product: Some("Serielles USB-Gerät (COM5)".to_string()),
        }),
    };

    let discovered = DeviceDiscovery::parse_port_info(&port).expect("Should parse ESP32 device");
    assert_eq!(discovered.port_name, "COM5");
    assert_eq!(discovered.vid, 0x303a);
    assert_eq!(discovered.pid, 0x1001);
    assert_eq!(discovered.mac_address, "98:C3:77:46:10:60");
    assert_eq!(discovered.role, WorkerRole::WorkerA);
}

#[test]
fn test_parse_port_info_esp32_c3_worker_b() {
    let port = SerialPortInfo {
        port_name: "COM6".to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid: 0x303a,
            pid: 0x1001,
            serial_number: Some("98:c3:77:45:b3:c0".to_string()),
            manufacturer: Some("Microsoft".to_string()),
            product: Some("Serielles USB-Gerät (COM6)".to_string()),
        }),
    };

    let discovered = DeviceDiscovery::parse_port_info(&port).expect("Should parse ESP32 device");
    assert_eq!(discovered.port_name, "COM6");
    assert_eq!(discovered.vid, 0x303a);
    assert_eq!(discovered.pid, 0x1001);
    assert_eq!(discovered.mac_address, "98:C3:77:45:B3:C0");
    assert_eq!(discovered.role, WorkerRole::WorkerB);
}

#[test]
fn test_parse_port_info_ignores_non_esp32() {
    let port = SerialPortInfo {
        port_name: "COM1".to_string(),
        port_type: SerialPortType::PciPort,
    };

    assert!(DeviceDiscovery::parse_port_info(&port).is_none());

    let other_usb = SerialPortInfo {
        port_name: "COM3".to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid: 0x046d,
            pid: 0xc52b,
            serial_number: Some("12345".to_string()),
            manufacturer: Some("Logitech".to_string()),
            product: Some("Receiver".to_string()),
        }),
    };

    assert!(DeviceDiscovery::parse_port_info(&other_usb).is_none());
}

#[test]
fn test_discover_from_ports() {
    let ports = vec![
        SerialPortInfo {
            port_name: "COM1".to_string(),
            port_type: SerialPortType::PciPort,
        },
        SerialPortInfo {
            port_name: "COM5".to_string(),
            port_type: SerialPortType::UsbPort(UsbPortInfo {
                vid: 0x303a,
                pid: 0x1001,
                serial_number: Some("98:C3:77:46:10:60".to_string()),
                manufacturer: Some("Microsoft".to_string()),
                product: Some("Serielles USB-Gerät (COM5)".to_string()),
            }),
        },
        SerialPortInfo {
            port_name: "COM6".to_string(),
            port_type: SerialPortType::UsbPort(UsbPortInfo {
                vid: 0x303a,
                pid: 0x1001,
                serial_number: Some("98:C3:77:45:B3:C0".to_string()),
                manufacturer: Some("Microsoft".to_string()),
                product: Some("Serielles USB-Gerät (COM6)".to_string()),
            }),
        },
    ];

    let devices = DeviceDiscovery::discover_from_ports(ports);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].role, WorkerRole::WorkerA);
    assert_eq!(devices[1].role, WorkerRole::WorkerB);
}

#[test]
fn test_discover_from_ports_assigns_unknown_boards_to_unassigned_slots() {
    let make_esp32_port = |name: &str, serial: &str| SerialPortInfo {
        port_name: name.to_string(),
        port_type: SerialPortType::UsbPort(UsbPortInfo {
            vid: 0x303a,
            pid: 0x1001,
            serial_number: Some(serial.to_string()),
            manufacturer: Some("Espressif".to_string()),
            product: Some("USB JTAG/serial debug unit".to_string()),
        }),
    };

    // Two brand-new boards with unknown MACs get WorkerA then WorkerB; a third stays Unknown
    let devices = DeviceDiscovery::discover_from_ports(vec![
        make_esp32_port("COM7", "AA:BB:CC:DD:EE:01"),
        make_esp32_port("COM8", "AA:BB:CC:DD:EE:02"),
        make_esp32_port("COM9", "AA:BB:CC:DD:EE:03"),
    ]);
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[0].role, WorkerRole::WorkerA);
    assert_eq!(devices[1].role, WorkerRole::WorkerB);
    assert_eq!(devices[2].role, WorkerRole::Unknown);

    // Unknown board listed BEFORE known WorkerA gets WorkerB (not WorkerA)
    let devices2 = DeviceDiscovery::discover_from_ports(vec![
        make_esp32_port("COM4", "11:22:33:44:55:66"),
        make_esp32_port("COM5", "98:C3:77:46:10:60"),
    ]);
    assert_eq!(devices2.len(), 2);
    assert_eq!(devices2[0].role, WorkerRole::WorkerB);
    assert_eq!(devices2[1].role, WorkerRole::WorkerA);

    // Unknown board with known WorkerB gets WorkerA
    let devices3 = DeviceDiscovery::discover_from_ports(vec![
        make_esp32_port("COM6", "98:C3:77:45:B3:C0"),
        make_esp32_port("COM10", "22:33:44:55:66:77"),
    ]);
    assert_eq!(devices3.len(), 2);
    assert_eq!(devices3[0].role, WorkerRole::WorkerB);
    assert_eq!(devices3[1].role, WorkerRole::WorkerA);
}
