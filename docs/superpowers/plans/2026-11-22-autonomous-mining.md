# Autonomous Mining Implementation Plan

**Goal:** ehrlich messbare CPU-/ESP32-Verwaltung mit kontrolliertem Multi-Coin-Routing.
**Architecture:** Rust-Dienst, beaufsichtigtes XMRig, lokale JSON-Konfiguration, statisches UI.
**Spec:** ../specs/2026-11-22-autonomous-mining-design.md

## Global Constraints

Kein automatisches Flashen. Keine Auszahlung erfinden. Laptop-Ressourcen begrenzen.
Keine Seeds, Passwörter oder lokalen Kontodaten committen.

## Review Focus

Veraltete Bewertungsdaten; häufige Coin-Wechsel; abgestürzter Miner; unbestätigte
Board-Ziele; Unterschied zwischen Shares, theoretischem Brutto und Auszahlung.

## Aufgaben

- [ ] Stratum/Coordinator: echte Proof-of-Work-Prüfung, strikte Antworten, genaue Hashzähler,
  ungültige Arbeit nach Disconnect verwerfen; Regressionen ausführen.
- [ ] Hardware/Main: konservativer CPU-Modus, Telemetrie ohne Reflash, keine fiktiven Sensoren.
- [ ] Autonomy: Profile validieren, Netto-Ranking und Hysterese testen; XMRig starten/stoppen,
  Fehler-Backoff und lokale API anbinden; Konfiguration persistent halten.
- [ ] UI: Übersicht/Worker/Evidenz/Einstellungen, sichere lokale Steuerung, klare Schätzungen.
- [ ] Dokumentation und Musterkonfiguration; Workspace-Tests, Build, Live-Prüfung und Git-Push.
