# SpreadMine: nachvollziehbares autonomes Mining

Ziel: CPU und zwei vorhandene ESP32-C3 sinnvoll getrennt verwalten, echte
Share-Bestätigungen anzeigen, Auszahlungen nicht erfinden und den Laptop nutzbar halten.
Der Nutzer hat direkte Umsetzung und parallele Agenten ausdrücklich beauftragt.

## Entscheidungen

- Rust-Workspace beibehalten; statisches deutsches Dashboard ohne neues Frontend-Framework.
- ESP32 behalten NerdMiner/SHA256d. Pool-Zielvorgaben gelten erst nach tatsächlicher
  Konfiguration als angewendet. Kein automatisches Flashen oder Löschen beim Start.
- CPU: XMRig als separat beaufsichtigter Prozess mit expliziten Profilen für unterstützte
  Algorithmen. Ein Profil enthält Pool, öffentlichen Benutzernamen, Algorithmus, gemessene
  Leistung und Leistungskosten. Keine fremden Wallets als CPU-Auszahlungsziele.
- Auswahl nach geschätztem Nettoertrag aus frischen Eingabedaten, Wechselhysterese,
  Mindestlaufzeit und Fehler-Abkühlzeit. Bei unbekannter Ökonomie kein Gewinnversprechen;
  nur explizit freigegebener Lernbetrieb darf unbekannte/negative Erträge akzeptieren.
- Live-API des eigenen XMRig liest Hashrate und bestätigte/rejected Shares. Sie beweist
  weder Pool-Guthaben noch Auszahlungen. Diese Felder bleiben unbekannt.
- Neue lokale Konfiguration enthält keine Seeds und wird nicht committed.
- Native SHA256-CPU bleibt expliziter Legacy-Modus; Auto-Modus vermeidet nutzloses
  SHA256-Hashing ohne rentables konfiguriertes Profil.

## Alternativen

Alles selbst implementieren würde mehrere Konsensalgorithmen und Protokolle benötigen.
Nur Pool-Latenz optimieren würde keine nachgewiesenen Erträge liefern. Gewählt wird
eine kleine Prozessaufsicht mit dem etablierten XMRig und expliziter wirtschaftlicher
Entscheidung, passend zum Auftrag zur effizienten autonomen Umsetzung.

## Abnahme

Workspace-Tests, Regressionen für falsche Share-Bestätigung und Routing-Grenzfälle,
Build, lokaler HTTP-Smoke-Test und beobachtete USB-Telemetrie. Kein Claim tatsächlicher
Erträge ohne Gutschrift-/Transaktionsnachweis. Änderungen committen und auf GitHub pushen.
