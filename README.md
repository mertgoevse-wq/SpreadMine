# SpreadMine

Lokales deutsches Mining-Cockpit für eine Laptop-CPU und zwei ESP32-C3 mit
NerdMiner. Rust-Dienst mit USB-Telemetrie, Stratum V1, eigenem SHA256d-Miner
und beaufsichtigtem XMRig für CPU-Algorithmen.

## Start unter Windows

Voraussetzungen: Rust mit MSVC-Toolchain; die Boards müssen bereits konfiguriert sein.

```powershell
./scripts/install-xmrig.ps1
Copy-Item config/autonomy.example.json config/autonomy.local.json
# In der lokalen Datei öffentliche Empfangsadresse und enabled konfigurieren.
cargo run --release -p spreadmine-cli -- run --cpu-mode auto
```

Cockpit: <http://127.0.0.1:8080>. Keine Seeds oder privaten Schlüssel nötig.
Lokale Konfiguration, Miner-Dateien und Logs werden nicht in Git eingecheckt.
Stoppen der CPU-Automatik im Cockpit bleibt auch über Neustarts erhalten.
Ctrl+C beendet den Dienst und den beaufsichtigten CPU-Miner.

## CPU: mehrere Coins und Pools

Die Vorlage nutzt den **MoneroOcean-XMRig-Fork**. Dieser vermisst unterstützte
Algorithmen und lässt den Pool anhand gemessener Leistung Arbeit zuweisen;
ausgezahlt wird XMR. Das ist eine poolabhängige Auswahl und keine Garantie,
global den besten Coin oder einen Gewinn zu erzielen.

Weitere Profile können CPU-Algorithmen wie `rx/0`, `rx/wow`, `rx/arq` oder `gr`
mit passenden Pool-/Wallet-Zugangsdaten nutzen. Ein RandomX-Profil für
`rx.unmineable.com:443`, TLS, Benutzer `BTC:DEINE_BTC_ADRESSE.worker`, ermöglicht
XMR-Mining mit BTC-Gutschrift beim Anbieter. Die BTC-Auszahlungsgrenze betrug
bei der Recherche am 22.11.2026 **0,00075 BTC**; Gebühren, Schwellen und
Verfügbarkeit beim Anbieter prüfen. Kleinstbeträge können lange darunter bleiben.

Der lokale Supervisor:

- startet einen CPU-Miner und nutzt dessen authentifizierte lokale API;
- setzt standardmäßig 50 % Threadbudget, niedrige Priorität, Yield und
  Pause auf Batterie; dies ist kein hartes CPU-Auslastungslimit;
- schreibt keine MSR-Register und benötigt keine Administratorrechte;
- bevorzugt frische geschätzte Nettoerträge, wenn Vergleichsdaten vorliegen;
- berücksichtigt angegebene Leistung, Gebühren und Strompreis;
- verhindert häufige Wechsel mit 15 Minuten Mindestlaufzeit und 10 % Hysterese;
- kühlt abgestürzte Routen ab und wechselt nach 15 Minuten ohne angenommene
  Shares zur Alternative; Erstbenchmarks können mehrere Minuten dauern.

`allow_unpriced: true` erlaubt ausdrücklich Betrieb ohne belastbare
Gewinnbewertung. Bei mehreren unbewerteten Profilen bleibt das aktive Profil
erhalten; beim Start entscheidet die Profil-ID. Bei `false` bleibt die CPU
ohne frisches positiv bewertetes Profil aus.

Ein optionaler HTTPS-Preisfeed je Profil liefert
`{"eur_per_khs_day": 0.10, "timestamp": 1795370000}`. Das ist ein dokumentiertes
Adapterformat, kein eingebauter Marktfeed. `hashrate_hs` muss für diesen
Algorithmus und dieses Threadbudget gemessen sein. `power_watts` ist eine
Eingabe, keine Messung. Gebühren inklusive Miner-Spende im Profil angeben.
Alte oder zukünftige Quotes werden abgewiesen.

## ESP32: vorhandene NerdMiner bleiben eigenständig

NerdMiner auf ESP32-C3 arbeitet mit Bitcoin/SHA256d und niedrigschwelligen
Solo-Endpunkten. USB transportiert Telemetrie; die Pool-Verbindung läuft
über WLAN. RandomX benötigt deutlich mehr Speicher als diese Boards besitzen.
Andere Firmware/Coins werden nicht automatisch geflasht.

Zielvorgabe und beobachteter Pool werden getrennt angezeigt. Ein neuer Soll-Pool
ist noch keine erfolgreiche Umkonfiguration. Der Start flasht und löscht keine
Boards. Diagnose: `cargo run -p spreadmine-device --example telemetry_snapshot`.
Firmware-Zähler sind Gerätemeldungen, keine unabhängige Pool-Prüfung.

## Was als Ertrag gilt

Hashrate und angenommene Shares beweisen keine Auszahlung. Das Cockpit trennt:

1. Arbeit und die jeweilige Messquelle;
2. vom CPU-Miner gemeldete Pool-Antworten in `logs/cpu-evidence.jsonl`;
3. MoneroOcean-Guthaben und Zahlungen laut Wallet-API mit Quelle und Abrufzeit;
4. theoretischen Bitcoin-Bruttoertrag mit ausdrücklich statischen Annahmen.

Pool-API-Zahlungen sind keine unabhängige Onchain-Verifikation. Fehlende Daten
werden nicht durch erfundene Einnahmen ersetzt. Hashraten unterschiedlicher
Algorithmen werden nicht addiert. Ohne Sensorbackend ist unter Windows keine
CPU-Temperatur bekannt; thermische Regelung bleibt bei Firmware/OS.

## Entwicklung

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

Native SHA256-CPU explizit: `cargo run --release -p spreadmine-cli -- run --cpu-mode sha256 --threads 6`.
CPU aus: `--cpu-mode off`. Der Stratum-Testserver prüft echte PoW, kann aber
keine vollständigen Solo-Blöcke veröffentlichen. Stratum V2, eine React-App
und ein KI-Profitmodell sind nicht implementiert.

## Referenzen

- [NerdMiner-Firmware und kompatible Pools](https://github.com/BitMaker-hub/NerdMiner_v2)
- [MoneroOcean-XMRig](https://github.com/MoneroOcean/xmrig)
- [XMRig: Algorithmen](https://xmrig.com/docs/algorithms)
- [XMRig: RandomX-Speicher/Cache](https://xmrig.com/docs/miner/randomx-optimization-guide)
- [XMRig: Pool-Konfiguration](https://xmrig.com/docs/miner/config/pool)
- [unMineable: BTC-Auszahlung und Endpunkte](https://unmineable.com/coins/BTC)

Lizenz des eigenen Projekts: MIT. Der separat heruntergeladene XMRig steht
unter GPLv3; dessen Lizenz und Quelltext gelten eigenständig.
