'use strict';
const $ = id => document.getElementById(id);
const number = (n, digits = 0) => Number(n || 0).toLocaleString('de-DE', { maximumFractionDigits: digits });
const text = (id, value) => { $(id).textContent = value == null || value === '' ? '—' : String(value); };
let lastAutonomy = null;
let lastPoll = 0;
let polling = false;
let busy = false;
let noticeTimer;
let configurationLoaded = false;
function rate(n) {
  n = Math.max(0, Number(n) || 0);
  for (const [scale, unit] of [[1e12,'TH/s'],[1e9,'GH/s'],[1e6,'MH/s'],[1e3,'kH/s']]) {
    if (n >= scale) return number(n / scale, 2) + ' ' + unit;
  }
  return number(n, 2) + ' H/s';
}
function uptime(s) {
  s = Math.max(0, Math.floor(Number(s) || 0));
  return [Math.floor(s / 3600), Math.floor(s / 60) % 60, s % 60].map(v => String(v).padStart(2, '0')).join(':');
}
function notice(message, error = false) {
  clearTimeout(noticeTimer);
  $('notice').textContent = message;
  $('notice').className = 'notice' + (error ? ' error' : '');
  $('notice').hidden = false;
  noticeTimer = setTimeout(() => { $('notice').hidden = true; }, error ? 15000 : 7000);
}
function pill(el, label, kind = 'neutral') { el.textContent = label; el.className = 'pill ' + kind; }
function td(row, value) { const cell = document.createElement('td'); cell.textContent = String(value ?? '—'); row.appendChild(cell); return cell; }
async function request(path, payload) {
  const response = await fetch(path, payload === undefined ? { cache: 'no-store' } : {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload)
  });
  const data = await response.json();
  if (!response.ok || data.ok === false) {
    const boardErrors = (data.flash_results?.results || data.results || []).filter(r => r.ok === false || r.success === false).map(r => r.error || r.message).join('; ');
    throw new Error(data.error || data.flash_results?.error || boardErrors || 'Aktion konnte nicht abgeschlossen werden.');
  }
  return data;
}
function renderBoard(id, board) {
  const card = $(id);
  const field = name => card.querySelector('[data-field="' + name + '"]');
  const connected = Boolean(board?.connected);
  const age = board?.last_seen_secs ? Math.max(0, Math.floor(Date.now() / 1000) - board.last_seen_secs) : null;
  const fresh = connected && age != null && age < 60;
  field('port').textContent = board?.port_name || 'Kein USB-Gerät erkannt';
  pill(field('status'), !connected ? 'Nicht verbunden' : fresh ? 'USB verbunden' : 'Daten veraltet', fresh ? 'good' : 'neutral');
  field('rate').textContent = connected ? rate((board.stats?.hashrate_khs || 0) * 1000) : '—';
  field('endpoint').textContent = board?.assigned_pool ? board.assigned_pool + ':' + board.assigned_port + (board.assigned_mode ? ' · ' + board.assigned_mode : '') : 'Noch nicht gemeldet';
  field('shares').textContent = connected ? number(board.stats?.shares) : '—';
  field('age').textContent = age == null ? 'Noch keine Telemetrie' : 'vor ' + number(age) + ' s';
  field('note').textContent = !connected ? 'Board über ein USB-Datenkabel verbinden. Es wird keine Hashrate angenommen.' : !fresh ? 'Die letzte Gerätemeldung ist veraltet. Eine aktive Pool-Verbindung ist nicht bestätigt.' : 'Hashrate und Shares vom Board gemeldet. Keine unabhängige Pool- oder Zahlungsbestätigung.';
}
function renderBitcoin(data) {
  const d = data.dashboard;
  const e = data.earnings || {};
  const strat = data.strategy || {};
  const snap = d.esp32_snapshot || {};
  const boards = [snap.worker_a, snap.worker_b].filter(b => b?.connected).length;
  text('cluster-rate', rate(e.total_cluster_hashrate_hs));
  text('cluster-rate-sub', 'PC ' + rate(d.current_hashrate) + ' · ESP32 ' + rate((snap.combined_hashrate_khs || 0) * 1000));
  text('board-count', boards + ' / 2');
  text('board-count-sub', boards ? 'Hashrate von der Firmware gemeldet' : 'Noch keine USB-Verbindung');
  pill($('system-pill'), boards || d.stratum_connected ? 'Telemetrie verfügbar' : 'Warte auf Worker', boards || d.stratum_connected ? 'good' : 'neutral');
  $('proof-shares').replaceChildren(document.createTextNode(number(d.shares_accepted)));
  const proofLabel = document.createElement('span'); proofLabel.textContent = 'akzeptierte Bitcoin-CPU-Shares'; $('proof-shares').appendChild(proofLabel);
  text('cpu-tier', d.cpu_tier + ' · ' + number(d.active_threads) + ' Threads');
  pill($('cpu-status'), d.stratum_connected ? 'Stratum verbunden' : 'Stratum getrennt', d.stratum_connected ? 'good' : 'neutral');
  text('cpu-rate', rate(d.current_hashrate));
  text('cpu-endpoint', d.stratum_url || 'Kein Ziel');
  text('cpu-shares', number(d.shares_accepted) + ' / ' + number(d.shares_rejected));
  text('cpu-uptime', uptime(d.uptime_secs));
  renderBoard('board-a', snap.worker_a); renderBoard('board-b', snap.worker_b);
  pill($('strategy-pill'), strat.label || '—', 'accent');
  document.querySelectorAll('[data-strategy]').forEach(button => {
    const active = button.dataset.strategy === strat.id;
    button.classList.toggle('active', active); button.setAttribute('aria-pressed', String(active));
  });
  const routes = data.desired_routing || {};
  $('routing-lines').replaceChildren();
  for (const [key, label] of [['cpu', 'PC · Soll'], ['worker_a', 'ESP32 A · Soll'], ['worker_b', 'ESP32 B · Soll']]) {
    const target = routes[key]; const line = document.createElement('div'); line.className = 'routing-line';
    const name = document.createElement('span'); name.textContent = label;
    const value = document.createElement('strong');
    // A requested Pool label may still resolve to a Solo fallback. Never imply payout eligibility.
    value.textContent = target ? target.host + ':' + target.port + ' · ' + (target.mode === 'Pool' ? 'Pool-Ziel · Vergütung nicht bestätigt' : target.mode) : '—';
    line.append(name, value); $('routing-lines').appendChild(line);
  }
  text('evidence-cpu', number(d.shares_accepted) + ' / ' + number(d.shares_rejected));
  text('estimate-rate', number(e.daily_projection_sats, 8) + ' Sats / Tag');
  text('estimate-assumptions', 'Modell mit ' + number(e.network_hashrate_ehs_assumption, 1) + ' EH/s und ' + number(e.btc_price_eur_assumption) + ' €/BTC. Statische Annahmen, ohne Gebühren und Stromkosten; kein Guthaben oder Gewinn.');
  const probability = Number(e.solo_block_chance_annual_pct) || 0;
  text('solo-chance', probability > 0 ? probability.toExponential(2).replace('.', ',') + ' %' : 'Keine Solo-Leistung erfasst');
  text('wallet-address', data.wallet_address);
  $('threads').replaceChildren();
  const maxRate = Math.max(1, ...(d.thread_metrics || []).map(t => Number(t.hashrate) || 0));
  for (const thread of d.thread_metrics || []) {
    const row = document.createElement('tr'); td(row, '#' + thread.id); td(row, thread.is_p_core ? 'P-Core' : 'E-Core'); td(row, rate(thread.hashrate));
    const barCell = document.createElement('td'); const bar = document.createElement('div'); bar.className = 'relative-bar'; bar.setAttribute('aria-label', number(thread.hashrate / maxRate * 100) + ' % des schnellsten Threads');
    const fill = document.createElement('span'); fill.style.width = Math.min(100, Math.max(0, thread.hashrate / maxRate * 100)) + '%'; bar.appendChild(fill); barCell.appendChild(bar); row.appendChild(barCell); $('threads').appendChild(row);
  }
  $('pools').replaceChildren();
  for (const pool of d.pool_benchmarks || []) {
    const row = document.createElement('tr'); td(row, pool.endpoint.name + ' · ' + pool.endpoint.host + ':' + pool.endpoint.port); td(row, pool.endpoint.kind === 'Solo' ? 'Solo' : 'Pool'); td(row, pool.stratum_latency_ms != null ? pool.stratum_latency_ms + ' ms' : pool.reachable ? 'TCP erreichbar' : 'Keine Antwort'); td(row, pool.authorized ? 'Akzeptiert' : 'Nicht autorisiert'); $('pools').appendChild(row);
  }
  text('logs', (d.recent_logs || []).slice().reverse().join('\n') || 'Noch keine Ereignisse.');
}
function readableState(state) {
  return ({ disabled:'Gestoppt', idle:'Bereit', running:'Aktiv', mining:'Aktiv', waiting:'Wartet', waiting_for_config:'Profil fehlt', waiting_for_quote:'Kurs fehlt', error:'Fehler', stopped:'Gestoppt', starting:'Startet', cooling_down:'Wartezeit', no_profile:'Profil fehlt' })[String(state).toLowerCase()] || String(state || 'Bereit').replaceAll('_', ' ');
}
function renderAutonomy(data) {
  lastAutonomy = data;
  if (!configurationLoaded && data.config) {
    $('profile-config').value = JSON.stringify(editableConfig(data.config), null, 2);
    $('miner-path').value = data.config.miner_path || '';
    $('electricity').value = data.config.electricity_eur_kwh ?? 0;
    $('cpu-budget').value = data.config.max_cpu_percent ?? 50;
    configurationLoaded = true;
  }
  const active = Boolean(data.active_profile);
  const hasError = Boolean(data.last_error);
  pill($('auto-state'), readableState(data.state), hasError ? 'bad' : active ? 'accent' : 'neutral');
  text('auto-title', active && data.hashrate_hs == null ? 'Deine CPU wird vorbereitet.' : active ? 'Deine CPU ist am Werk.' : data.enabled ? 'Die Automatik sucht ein Ziel.' : 'Bereit, wenn du es bist.');
  text('auto-reason', data.reason || 'Wählt ein geeignetes konfiguriertes Profil und startet den lokalen Miner.');
  text('active-profile', data.active_profile || 'Kein Profil aktiv');
  text('auto-hashrate', active && data.hashrate_hs != null ? rate(data.hashrate_hs) : '—');
  const age = data.last_sample ? Math.max(0, Math.floor(Date.now() / 1000) - data.last_sample) : null;
  text('auto-share-line', number(data.accepted) + ' akzeptiert · ' + number(data.rejected) + ' abgelehnt' + (age != null ? ' · Messung vor ' + number(age) + ' s' : ' · Noch keine Messung'));
  text('evidence-auto', number(data.accepted) + ' / ' + number(data.rejected));
  if (active) {
    const label = document.createElement('span'); label.textContent = 'akzeptierte Automatik-CPU-Shares';
    $('proof-shares').replaceChildren(document.createTextNode(number(data.accepted)), label);
    text('proof-source', 'Quelle: lokale Miner-API · Pool-Antworten' + (data.current_algorithm ? ' · ' + data.current_algorithm : ''));
  }
  $('auto-error').hidden = !hasError; text('auto-error', data.last_error);
  $('start-auto').disabled = busy || Boolean(data.enabled) || data.runtime_available === false; $('stop-auto').disabled = busy || !data.enabled;
  if (data.runtime_available === false) text('auto-reason', 'CPU-Automatik erfordert einen Dienststart mit --cpu-mode auto.');
  text('config-path', data.config_path || '');
  $('profile-list').replaceChildren();
  for (const profile of data.profiles || []) {
    const row = document.createElement('div'); row.className = 'profile-item';
    const name = document.createElement('span'); name.textContent = profile.id + ' · ' + (profile.coin || '') + ' / ' + (profile.algorithm || (profile.pool_managed ? 'Pool-Automatik' : 'offen'));
    const label = document.createElement('span'); label.textContent = profile.pool_managed ? 'Pool wählt Algorithmus' : profile.net_eur_day != null ? number(profile.net_eur_day, 4) + ' €/Tag · Modell' : 'Ohne aktuelle Ertragsquote';
    row.append(name, label); $('profile-list').appendChild(row);
  }
  if (!data.profiles?.length) text('profile-list', 'Noch kein CPU-Profil eingerichtet.');
  renderPoolReport(data.pool_report);
}
function renderPoolReport(report) {
  const now = Math.floor(Date.now() / 1000);
  const timestamp = Number(report?.fetched_at) || 0;
  const fresh = timestamp > 0 && timestamp <= now + 30 && now - timestamp <= 600;
  const date = timestamp ? new Date(timestamp * 1000).toLocaleString('de-DE') : '';
  const valid = report && Number.isFinite(report.due_xmr) && Number.isFinite(report.paid_xmr) && report.due_xmr >= 0 && report.paid_xmr >= 0;
  $('pool-credit').className = 'unavailable'; $('pool-paid').className = 'unavailable';
  if (!valid || !fresh) {
    text('pool-credit', timestamp ? 'Daten veraltet' : 'Nicht angebunden');
    text('pool-paid', timestamp ? 'Daten veraltet' : 'Nicht nachgewiesen');
    text('pool-credit-source', timestamp ? 'Zuletzt abgefragt: ' + date : 'Kein Pool-Kontostand verfügbar');
    text('pool-paid-source', 'Kein aktueller Pool-Bericht verfügbar');
    text('pool-report-status', timestamp ? 'Nicht aktuell' : 'Noch nicht abgefragt');
    text('pool-report-detail', timestamp ? 'Letzte Abfrage: ' + date + '. Es wird kein aktueller Kontostand behauptet.' : 'Guthaben und Zahlungen sind erst mit einem Pool-Bericht belegbar.');
    return;
  }
  text('pool-credit', number(report.due_xmr, 12) + ' XMR');
  text('pool-paid', number(report.paid_xmr, 12) + ' XMR');
  text('pool-credit-source', report.provider + ' · Abfrage ' + date);
  text('pool-paid-source', number(report.transaction_count) + ' Transaktionen vom Pool gemeldet');
  text('pool-report-status', 'Pool-Angabe · ' + report.coin);
  text('pool-report-detail', report.provider + ' · ' + date + ' · Quelle: ' + (report.source_url || 'Pool-API') + '. Keine unabhängige Onchain-Bestätigung.');
}
async function refresh() {
  if (polling) return;
  polling = true;
  try {
    const results = await Promise.allSettled([request('/api/status'), request('/api/autonomy')]);
    if (results[0].status === 'fulfilled' && results[0].value.dashboard) {
      renderBitcoin(results[0].value); lastPoll = Date.now();
      $('connection-dot').className = 'dot good'; text('connection-text', 'Lokal verbunden');
      text('updated-at', '· ' + new Date().toLocaleTimeString('de-DE'));
    } else { throw results[0].reason || new Error('Status fehlt'); }
    if (results[1].status === 'fulfilled') renderAutonomy(results[1].value);
    else { pill($('auto-state'), 'Status nicht verfügbar', 'bad'); text('auto-title', 'Status derzeit nicht verfügbar.'); text('auto-hashrate', '—'); text('auto-reason', 'CPU-Automatik konnte nicht abgefragt werden.'); renderPoolReport(null); }
  } catch (error) {
    $('connection-dot').className = 'dot bad'; text('connection-text', 'Verbindung unterbrochen');
    pill($('system-pill'), 'Daten nicht aktuell', 'bad');
    pill($('auto-state'), 'Status nicht aktuell', 'bad');
    pill($('cpu-status'), 'Status nicht aktuell', 'neutral');
    text('auto-title', 'Status derzeit nicht verfügbar.');
    text('auto-hashrate', '—');
    for (const id of ['board-a', 'board-b']) pill($(id).querySelector('[data-field="status"]'), 'Daten nicht aktuell', 'neutral');
    renderPoolReport(null);
    text('updated-at', lastPoll ? '· letzter Stand ' + new Date(lastPoll).toLocaleTimeString('de-DE') : '');
  } finally { polling = false; }
}
function editableConfig(config) {
  // Preserve secrets by omitting the redacted values from round trips.
  return JSON.parse(JSON.stringify(config || { enabled: false, profiles: [] }), (key, value) => key === 'password' ? undefined : value);
}
async function action(button) {
  if (busy) return;
  const kind = button.dataset.action;
  if (kind === 'load-config') {
    if (!lastAutonomy?.config) { notice('Aktuelle Konfiguration ist noch nicht verfügbar.', true); return; }
    $('profile-config').value = JSON.stringify(editableConfig(lastAutonomy.config), null, 2);
    notice('Konfiguration geladen. Gespeicherte Passwörter werden nicht angezeigt.'); return;
  }
  if (button.dataset.fullFlash && !window.confirm('Vollständiger Firmware-Flash: Firmware und Einstellungen auf ' + button.dataset.fullFlash + ' werden gelöscht. Jetzt ausführen?')) return;
  busy = true; document.querySelectorAll('button').forEach(b => { b.disabled = true; });
  let message = 'Änderung übernommen.';
  try {
    if (button.dataset.strategy) {
      const result = await request('/api/mode', { strategy: button.dataset.strategy, sync_esp32: $('sync-boards').checked });
      message = 'Bitcoin-Strategie angefordert: ' + result.label + '. Aktive Geräteverbindung anhand der Telemetrie prüfen.';
    } else if (button.dataset.flash || button.dataset.fullFlash) {
      await request('/api/flash', { target: button.dataset.flash || button.dataset.fullFlash, full: Boolean(button.dataset.fullFlash) }); message = 'Gerätekonfiguration geschrieben. Neue Telemetrie abwarten.';
    } else if (kind === 'start-auto') { await request('/api/autonomy/start', {}); message = 'CPU-Automatik eingeschaltet. Der Status zeigt, ob ein Miner gestartet werden konnte.'; }
    else if (kind === 'stop-auto') { await request('/api/autonomy/stop', {}); message = 'CPU-Automatik gestoppt.'; }
    else if (kind === 'save-config') { const config = JSON.parse($('profile-config').value); await request('/api/autonomy/config', config); configurationLoaded = false; message = 'CPU-Konfiguration gespeichert.'; }
    else if (kind === 'save-basic') {
      if (!configurationLoaded) throw new Error('Konfiguration ist noch nicht geladen.');
      const electricity = Number($('electricity').value); const budget = Number($('cpu-budget').value);
      if (!Number.isFinite(electricity) || electricity < 0 || !Number.isInteger(budget) || budget < 1 || budget > 100) throw new Error('Gültigen Strompreis und Threadbudget von 1 bis 100 eingeben.');
      await request('/api/autonomy/config', { miner_path: $('miner-path').value, electricity_eur_kwh: electricity, max_cpu_percent: budget });
      configurationLoaded = false; message = 'Grundeinstellungen gespeichert.';
    }
    else if (kind === 'benchmark') { await request('/api/benchmark-pools', {}); message = 'Bitcoin-Endpunkte geprüft.'; }
    else if (kind === 'switch') { const result = await request('/api/auto-switch', {}); message = result.switched ? 'Neues Bitcoin-Ziel angefordert: ' + result.cpu_endpoint : 'Bitcoin-Ziel beibehalten: ' + result.cpu_endpoint; }
    notice(message);
  } catch (error) { notice(error.message, true); }
  finally {
    busy = false; document.querySelectorAll('button').forEach(b => { b.disabled = false; });
    if (lastAutonomy) renderAutonomy(lastAutonomy);
    await refresh();
  }
}
document.addEventListener('click', event => {
  const button = event.target.closest('button[data-action],button[data-strategy],button[data-flash],button[data-full-flash]');
  if (button) action(button);
  const link = event.target.closest('.nav-link');
  if (link) document.querySelectorAll('.nav-link').forEach(el => el.classList.toggle('selected', el === link));
});
refresh();
setInterval(refresh, 3000);
