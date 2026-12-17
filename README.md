# SpreadMine

A comprehensive Bitcoin mining platform with native SHA-256d mining engine, Stratum V1/V2 support, solo/pool/hybrid mining modes, wallet management, AI integration, adaptive performance optimization, and a modern dashboard.

## Architecture

```
SpreadMine/
├── src/
│   ├── miner/
│   │   ├── engine/          # SHA-256d mining engine (Rust + SIMD)
│   │   ├── stratum/         # Stratum V1/V2 protocol implementation
│   │   ├── wallet/          # Bitcoin wallet management
│   │   └── optimization/    # Adaptive performance optimization
│   ├── dashboard/           # Modern web dashboard (React/TypeScript)
│   ├── ai/                  # AI integration for optimization
│   └── common/              # Shared utilities
├── tests/                   # Integration and unit tests
├── benchmarks/              # Performance benchmarks
├── scripts/                 # Build and deployment scripts
├── docs/                    # Documentation
└── config/                  # Configuration files
```

## Milestones

- **Milestone 0**: Project initialization, GitHub repo, development environment, reference analysis, engineering studio setup, SHA-256d reference implementation
- **Milestone 1**: Research, protocol validation, SHA-256d tests, mining architecture definition
- **Vertical Slice**: Python reference → native engine → Stratum V1 → share validation → mock Stratum server → E2E test → live mining

## Hardware Requirements

- CPU with SHA-NI (Intel SHA extensions) for optimal performance
- AVX2/SSE4.1 support
- Tested on: Intel 12th Gen Core i5-1245U (10 cores, 12 threads, SHA-NI support)

## Development Setup

```bash
# Install Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Install Python dependencies
pip install -r requirements.txt

# Install Node.js dependencies (for dashboard)
cd src/dashboard && npm install

# Build
cargo build --release

# Run tests
cargo test
cargo bench
```

## Repository-Inhalt

Neben dem Rust-Workspace gehören zum Projekt:

- `miners/esp32/` – Stratum-Probe-Skript (`stratum_probe.py`), Tests und Proof-Logs der ESP32-Worker
- `miners/xmrig/` – XMRig-6.26.0-Release für Windows (x64)
- `scripts/setup-references.ps1` / `scripts/setup-references.sh` – klont die 22 Referenz-Repos nach `../references` auf den dokumentierten Commit

Nicht im Repo (absichtlich ignoriert):

- `target/` (Build-Ausgabe) und `Cargo.lock` (wird beim ersten `cargo build` neu erzeugt)
- `firmware_backup/` – ESP32-Firmware-Dumps, die nur auf dem Ursprungsrechner liegen

## License

MIT