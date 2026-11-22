# Übergabe an Claude und Freebuff

## Auftrag und verbindliche Nutzerentscheidungen

SpreadMine soll Laptop-CPU und zwei ESP32-C3 sinnvoll betreiben, Coins/Pools
intelligent zuordnen, eine klare deutsche Oberfläche bieten und Erträge
nachvollziehbar unterscheiden. Der Nutzer hat parallele Agenten, Implementierung,
Hardware-Anbindung sowie Commit und Push ausdrücklich beauftragt.

- Strompreis laut Nutzer: **0 €/kWh**.
- Die bereits im Projekt hinterlegte BTC-Adresse gehört laut Nutzer ihm.
- Eigene öffentliche XMR-Adresse ist in `config/autonomy.local.json` eingerichtet.
- Keine privaten Schlüssel oder Seeds erforderlich. Lokale Konfiguration nicht committen.
- Bei **höchstens 9 % Rest im 5h-Kontingent**: keine neue Arbeit beginnen,
  Stand und Übergabe sichern, committen/pushen, dem Nutzer Status nennen und aufhören.
  Kontingent über `mcp__codex_app__get_usage_limits` lesen: 300-Minuten-Fenster,
  Rest = 100 - usedPercent. Keine Credits/Resets ohne ausdrücklichen Auftrag verwenden.

## Umgebung

Workspace: `C:\Users\Win11 Pro\Desktop\SpreadMine`, PowerShell, Windows11.
CPU: i5-1245U,10 Kerne/12 Threads,16GB RAM. ESP32-C3 an COM5/COM6.
GitHub: `mertgoevse-wq/SpreadMine` (privat), Defaultbranch `main`.
Arbeitsbranch: `codex/autonomous-mining`.

Der lokale Ausgangscommit `da12015` war ein importierter Snapshot mit eigener
Historie; `origin/main` hatte sechs getrennte Vorgängercommits. Nicht unbesehen
rebasing/force-pushen oder den Stand auf main ersetzen. Die veröffentlichte
Featurebranch soll die bestehende Remote-Historie erhalten.

## Umgesetzt

- Aufgeräumtes responsives Cockpit: `src/miner/cli/src/ui/`, eingebettet vom Rust-Dienst.
- `autonomy.rs`: beaufsichtigter XMRig, Profile, Konfigurationspersistenz, Laufzeit-
  Fingerprint, Stop/Start, Loopback-API mit Token, Hysterese/Abkühlzeiten,
  validierte frische externe Bewertungsquotes, Journal angenommener/abgelehnter Shares.
- Primäres lokales Profil: MoneroOcean mit Pool-Algorithmuswahl und XMR-Auszahlung.
  Alternative: RandomX bei unMineable mit BTC-Auszahlungskennung des Nutzers.
- CPU-Standard `auto` startet keinen ineffizienten nativen Bitcoin-CPU-Worker.
  XMRig hat50% Threadbudget-Hinweis, niedrige Priorität, Yield, Pause auf Batterie,
  keine MSR-Schreibzugriffe. Das ist kein hartes Auslastungs-/Temperaturlimit.
- MoneroOcean-XMRig6.26.0-mo5 lokal über Upstream-Release installiert und geprüft.
  Archiv-SHA256: `86c602dd5c2b91ea715b6d42ad0743c6bc410e6316506dc25ca936cf9768fc7c`.
- Echte Stratum-PoW-Prüfung statt simulierter Annahme, strikte `result:true`-Antwort,
  genaue Hashzähler, getrennte Nonce-Bereiche, keine alten Jobs nach Disconnect.
- Solo-Endpunkte nicht mehr als zahlende Pool-Angebote katalogisiert.
- Keine erfundenen Windows-CPU-Temperaturen. Robustere USB-Reconnects und veraltete
  Telemetrieunterdrückung. Kein automatisches Flashen beim Start.
- Soll-Ziele getrennt von beobachteten Board-Zielen. POSTs nur lokal/same-origin JSON.
- README ersetzt veraltete React/KI/StratumV2-Versprechen durch tatsächlichen Funktionsumfang.

## Belege und Grenzen

Beide Boards live gelesen: jeweils etwa262kH/s,42–43°C, WLAN und Pool-Verbindung
laut Firmware aktiv,0 Shares. Exakter Board-Pool/Wallet blieb unbekannt, da keine
Boot-Konfiguration ausgegeben wurde. Keine Boards geflasht oder zurückgesetzt.

MoneroOcean-Wallet-API wurde einmal per curl erfolgreich gelesen: amtDue0,
amtPaid0,txnCount0. Automatische reqwest-Abfrage muss im dauerhaften Betrieb
bestätigt werden; Fehler werden als `pool_report_error` im Autonomy-Status ausgegeben.

Ein zeitlich begrenzter lokaler Probelauf hat beide Boards und die Oberfläche
erfolgreich verbunden. XMRig kalibrierte Algorithmen, hatte noch keine bestätigten
Pool-Shares. Dieser Probelauf endet nach240s und ist kein dauerhaft gestarteter Dienst.
Der abschließende Laufstatus wird unten aktualisiert.

Theoretische BTC-Erträge sind KEIN Guthaben. CPU-Miner-API-Share-Antworten sind
KEINE Auszahlung. Pool-Berichte sind KEINE unabhängige Onchain-Verifikation.
Keine Garantie global maximaler Gewinne. Lokale Quote-Adapter sind optional;
der Hauptbetrieb delegiert die Algorithmuswahl an den Pool/Fork.
Native NerdMiner-Firmware unterstützt kein RandomX. Der integrierte Stratum-
Testserver kann keine vollständigen Solo-Blöcke veröffentlichen.

## Start und Diagnose

```powershell
./scripts/start-spreadmine.ps1
# Browser: http://127.0.0.1:8080
curl.exe -s http://127.0.0.1:8080/api/autonomy
Get-Content logs/cpu-miner.log -Tail 30
Get-Content logs/cpu-evidence.jsonl -Tail 5
cargo run -p spreadmine-device --example telemetry_snapshot
```

Serielle Diagnose nicht gleichzeitig mit dem Dienst öffnen. CPU über den Stop-Knopf
im Cockpit anhalten; dieser persistiert enabled=false. Ctrl+C beendet Dienst und
beaufsichtigten CPU-Miner sauber. Kein fremdes Mining-Programm pauschal beenden.
Aktuellen Lauf anhand `Get-Process spreadmine,xmrig` und API feststellen.

## Prüfungen und nächste Schritte

Bereits erfolgreich: vollständiger Workspace-Testlauf nach Korrekturen, Clippy
mit `--all-targets -- -D warnings`, JavaScript-Syntax und Desktop-Browser ohne
JavaScript-Fehler. Screenshots liegen lokal unter `logs/cockpit-desktop.png`.

Nach letzten Änderungen vor Abschluss erneut prüfen:

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo build --release -p spreadmine-cli
```

Prioritäten: abschließendes Review berücksichtigen; Release dauerhaft starten;
Kalibrierung bis zu echten Pool-Shares beobachten; Pool-Bericht verifizieren;
mobile Ansicht prüfen; Commit/Push und klare verbleibende Grenzen melden.
Keine ständigen Builds oder parallel redundanten Tests; Codeänderungen bündeln.

## Laufstatus / Zwischenstand 22.11.2026, ca.20:24 MEZ

- Code inklusive Cockpit, Supervisor und Regressionen auf GitHub:
  Featurecommit `99e272c`, Historien-Merge `62d636e`, Draft-PR
  https://github.com/mertgoevse-wq/SpreadMine/pull/1 .
- Vollständiger Workspace-Testlauf:159 Tests erfolgreich. Nach der letzten
  Prioritätskorrektur zusätzlich16 CLI-Library-Tests erfolgreich. Clippy über
  alle Targets mit `-D warnings` erfolgreich. Desktop und390px-Mobile ohne
  JavaScriptfehler; Mobile ohne horizontalen Überlauf.
- Dauerhafter Dienst: PID32368. Eigenes laufendes Image wurde in
  `target/release/spreadmine-running-62d636e.exe` umbenannt, damit ein neuer
  Release-Build die normale Ausgabedatei schreiben kann. Der Prozess läuft weiter.
- Beaufsichtigter XMRig: zuletzt PID27900, noch Erstkalibrierung,0 bestätigte Shares.
  Beide Boards weiter verbunden. Die CPU-Aufnahme ist noch kein Verdienstbeleg.
- Fehler der Pool-Abfrage diagnostiziert: Rustls mit gebündelten Roots meldete
  UnknownIssuer. Abhängigkeit auf `rustls-tls-native-roots` umgestellt; separater
  Diagnoselauf `cargo run -p spreadmine-cli --example pool_status -- PUBLIC_XMR_ADDRESS`
  lieferte erfolgreich amtDue0,amtPaid0,txnCount0. TLS-Prüfung bleibt aktiv.
- CPU-Prozess war unter Windows Idle stark ausgebremst. Eigenen XMRig temporär auf
  BelowNormal angehoben; künftige Starts verwenden `cpu.priority=1` statt0.
- Letzter Release-Build mit diesen beiden Korrekturen läuft noch. Nicht mehrere
  zusätzliche Builds starten. Laufenden Dienst erst ersetzen, wenn der neue Build
  vollständig fertig ist. `Get-Process cargo,rustc` und Dateizeit prüfen.
- Laufender Dienst hat noch den alten HTTP-Client. Automatische Pool-Berichte
  werden erst nach Wechsel auf den neuen Build funktionieren. Ein erster
  nativer-Roots-Diagnoseabruf hatte Timeout, Wiederholung war erfolgreich.

Nächster Schritt: neuen Release sicher starten. Vor einem erzwungenen Beenden
des eigenen Dienstes zuerst dessen CPU über `/api/autonomy/stop` anhalten, damit
kein verwaister Miner übrig bleibt. Stop persistiert enabled=false; für den
gewünschten Weiterbetrieb anschließend wieder aktivieren. Dienst sauber per
Ctrl+C beenden, wenn dessen Konsole verfügbar ist. Keine fremden Miner beenden.
Bei laufendem Service nicht nochmals Startskript öffnen (Port/USB-Kollisionen).

### Letzter gesicherter Stand ca.20:27 MEZ

Zusatzcommit `573f3c6` ist ebenfalls gepusht (native Windows-Roots,
CPU-Priorität1, Diagnosebeispiel und diese Übergabe). Arbeitsbranch und Draft-PR
oben bleiben maßgeblich. Der neueste Release-Build ist noch nicht fertig;
der laufende Dienst ist weiterhin der ältere umbenannte Build.

**Aktueller Blocker:** Nach `ALGO PERFORMANCE CALIBRATION COMPLETE` um20:25:17
beendete sich XMRig und `tools/xmrig/xmrig.exe` ist nicht mehr vorhanden.
Der Supervisor meldet daher Startfehler; kein CPU-Miner läuft mehr.
Ein Virenschutz-Eingriff wird geprüft, ist aber ohne Ereignisnachweis keine
gesicherte Ursache. Keine AV-Ausnahmen oder Abschaltungen vorgenommen und
den entfernten Miner nicht ungefragt erneut installiert. Die vorhandene
Kalibrierung steht in `logs/xmrig-runtime.json`; erhalten und prüfen.
Beide Boards liefern weiter ca.260–262kH/s, gemeldete Shares weiterhin0.

Abschluss:9% im5h-Fenster verbleibend (usedPercent91). Nutzergrenze erreicht;
Agent stellt die Arbeit ein. Keine weitere Implementierung oder Neuinstallation.
Finale Release-Build-Prozesse waren beim Abschluss noch aktiv (Tool-Sessions94084
und58051; erster Build aktiv, zweiter dahinter wartend). Der letzte Release-Build
wird ausdrücklich NICHT als erfolgreich abgeschlossen behauptet. Nicht blind
erneut bauen; zuerst laufende cargo/rustc-Prozesse und Ausgabedateizeit prüfen.
Code, Tests, Diagnose und dokumentierter Zwischenstand sind gepusht; Draft-PR#1
bleibt offen. Der laufende ältere Dienst und die eigenständigen Boards bleiben an.
Es sind noch keine Einnahmen nachgewiesen. Installation/Schutzsoftware und
CPU-Neustart zuerst klären, bevor irgendein Gewinnversprechen gemacht wird.

Anschließend API-Pool-Bericht, tatsächlich angenommene CPU-Shares und Cache-
Wiederverwendung nach abgeschlossener Kalibrierung prüfen. Bis dahin bleibt
der PR Entwurf. Auf keinen Fall regelmäßige Board-Erträge oder Auszahlungen
behaupten. Lokale Konfiguration und Logs bleiben unveröffentlicht.
