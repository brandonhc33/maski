#!/usr/bin/env node
// Validación nativa de Maski en Tauri/WebKitGTK mediante WebKitWebDriver.
//
// Uso: node scripts/native-validation/run.mjs <escenario...>
// Escenarios: engine, cycles, tray, autostart, errors, diagnostics, download, library, video, csp, hmr, browsers.
// `hmr` usa el binario de depuración (MASKI_BINARY=target/debug/maski-app) y Vite.
// Requisitos: `npx tauri build --no-bundle` (o `cargo build -p maski-app` para
// `hmr`), WebKitWebDriver, v4l2-ctl, ffmpeg, gdbus, python3 con Pillow/numpy y,
// para `download`, acceso a GitHub. No compilar mientras se mide.
//
// Lanza el binario de producción con XDG_DATA_HOME/XDG_CONFIG_HOME/XDG_CACHE_HOME
// y Descargas dentro de MASKI_NATIVE_DIR (por defecto /tmp/maski-native): no lee
// ni modifica las preferencias, modelos ni la biblioteca personal. Los escenarios
// con cámara exigen Maski cerrado y la webcam y la salida virtual libres; siempre
// detienen el motor antes de cerrar para restaurar los controles de la webcam.
// Con Maski abierto y el motor detenido, la salida sigue abierta en reposo.
// Los fotogramas capturados de la salida se borran al terminar salvo con
// MASKI_NATIVE_KEEP_FRAMES=1: contienen la imagen de la persona.
import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const binary = fs.realpathSync(process.env.MASKI_BINARY ?? path.join(root, "target/release/maski-app"));
const work = process.env.MASKI_NATIVE_DIR ?? "/tmp/maski-native";
const camera = process.env.MASKI_NATIVE_CAMERA ?? "/dev/video0";
const output = process.env.MASKI_NATIVE_OUTPUT ?? "/dev/video10";
const driverPort = Number(process.env.MASKI_NATIVE_DRIVER_PORT ?? 4445);
const started = performance.now();
const results = [];

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function log(message) {
  console.log(`[${((performance.now() - started) / 1000).toFixed(1).padStart(6)} s] ${message}`);
}
function check(name, ok, detail = "") {
  results.push({ name, ok });
  log(`${ok ? "PASA" : "FALLA"} · ${name}${detail ? ` · ${detail}` : ""}`);
  return ok;
}
function summary(values) {
  if (!values.length) return "sin muestras";
  const sorted = [...values].sort((a, b) => a - b);
  const at = (q) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
  return `n=${values.length} p50=${at(0.5).toFixed(1)} p95=${at(0.95).toFixed(1)} max=${sorted.at(-1).toFixed(1)} ms`;
}

// ---------- Sistema ----------

function processesUsing(node) {
  const users = new Set();
  for (const pid of fs.readdirSync("/proc").filter((entry) => /^\d+$/.test(entry))) {
    let fds;
    try { fds = fs.readdirSync(`/proc/${pid}/fd`); } catch { continue; }
    for (const fd of fds) {
      try { if (fs.readlinkSync(`/proc/${pid}/fd/${fd}`) === node) users.add(Number(pid)); } catch { /* cerrado */ }
    }
  }
  return [...users];
}
function descriptorsTo(pid, node) {
  try {
    return fs.readdirSync(`/proc/${pid}/fd`).filter((fd) => {
      try { return fs.readlinkSync(`/proc/${pid}/fd/${fd}`) === node; } catch { return false; }
    }).length;
  } catch { return 0; }
}
function processesWithExe(exe) {
  return fs.readdirSync("/proc").filter((entry) => /^\d+$/.test(entry)).filter((pid) => {
    try { return fs.readlinkSync(`/proc/${pid}/exe`) === exe; } catch { return false; }
  }).map(Number);
}
function childrenOf(pid) {
  return fs.readdirSync("/proc").filter((entry) => /^\d+$/.test(entry)).filter((child) => {
    try { return fs.readFileSync(`/proc/${child}/stat`, "utf8").split(") ")[1].split(" ")[1] === String(pid); } catch { return false; }
  }).map((child) => ({ pid: Number(child), comm: fs.readFileSync(`/proc/${child}/comm`, "utf8").trim() }));
}
function statusField(pid, field) {
  const line = fs.readFileSync(`/proc/${pid}/status`, "utf8").split("\n").find((entry) => entry.startsWith(`${field}:`));
  return line ? Number(line.split(/\s+/)[1]) : NaN;
}
const rssKiB = (pid) => statusField(pid, "VmRSS");
const threads = (pid) => statusField(pid, "Threads");
const openDescriptors = (pid) => fs.readdirSync(`/proc/${pid}/fd`).length;
function cameraControls() {
  const text = execFileSync("v4l2-ctl", ["-d", camera, "--get-ctrl=brightness,auto_exposure,exposure_time_absolute"], { encoding: "utf8" });
  return Object.fromEntries(text.trim().split("\n").map((line) => line.split(":").map((part) => part.trim())).map(([key, value]) => [key, Number.parseInt(value, 10)]));
}
const controlsText = (controls) => `brillo ${controls.brightness}, exposición ${controls.auto_exposure}, tiempo ${controls.exposure_time_absolute}`;
// La webcam, libre. La salida, con Maski abierto (`maskiPid`) y el motor
// detenido, sólo en sus manos y con un descriptor: el reposo; con Maski
// cerrado, libre.
function nodesFree(maskiPid) {
  const outputUsers = processesUsing(output);
  const outputReleased = maskiPid === undefined ? outputUsers.length === 0
    : outputUsers.length === 1 && outputUsers[0] === maskiPid && descriptorsTo(maskiPid, output) === 1;
  return processesUsing(camera).length === 0 && outputReleased;
}
// Procesos maski-app vivos (sin contar zombis pendientes de recolectar).
function runningMaski() {
  return fs.readdirSync("/proc").filter((entry) => /^\d+$/.test(entry)).filter((pid) => {
    try {
      return fs.readFileSync(`/proc/${pid}/comm`, "utf8").trim() === "maski-app"
        && fs.readFileSync(`/proc/${pid}/stat`, "utf8").split(") ")[1][0] !== "Z";
    } catch { return false; }
  });
}
function requireIdleHardware() {
  const running = runningMaski();
  if (running.length) throw new Error(`Maski ya está abierto (pid ${running.join(", ")}); no se interrumpe.`);
  const busy = [camera, output].map((node) => [node, processesUsing(node)]).filter(([, pids]) => pids.length);
  if (busy.length) throw new Error(`Nodos ocupados: ${busy.map(([node, pids]) => `${node} por ${pids.join(", ")}`).join("; ")}`);
}
function sha256(file) {
  return crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}
function captureOutputFrame(file) {
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "v4l2", "-i", output, "-frames:v", "1", file]);
  return file;
}
function pixelsOf(file, points) {
  const script = "import sys,json\nfrom PIL import Image\nimage=Image.open(sys.argv[1]).convert('RGB')\nprint(json.dumps([image.getpixel((int(x),int(y))) for x,y in json.loads(sys.argv[2])]))";
  return JSON.parse(execFileSync("python3", ["-c", script, file, JSON.stringify(points)], { encoding: "utf8" }));
}
const near = (pixel, color, tolerance = 40) => pixel.every((value, index) => Math.abs(value - color[index]) <= tolerance);

// ---------- Bandeja (StatusNotifierItem + dbusmenu) ----------

function gdbus(args) {
  return execFileSync("gdbus", ["call", "--session", ...args], { encoding: "utf8" });
}
function trayMenu(pid) {
  const registered = gdbus(["--dest", "org.kde.StatusNotifierWatcher", "--object-path", "/StatusNotifierWatcher",
    "--method", "org.freedesktop.DBus.Properties.Get", "org.kde.StatusNotifierWatcher", "RegisteredStatusNotifierItems"]);
  for (const item of registered.match(/'[^']+'/g) ?? []) {
    const value = item.slice(1, -1);
    const slash = value.indexOf("/");
    const [service, objectPath] = slash > 0 ? [value.slice(0, slash), value.slice(slash)] : [value, "/StatusNotifierItem"];
    try {
      const owner = gdbus(["--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus",
        "--method", "org.freedesktop.DBus.GetConnectionUnixProcessID", service]);
      if (Number(owner.match(/uint32 (\d+)/)?.[1]) !== pid) continue;
      const menu = gdbus(["--dest", service, "--object-path", objectPath, "--method", "org.freedesktop.DBus.Properties.Get",
        "org.kde.StatusNotifierItem", "Menu"]).match(/objectpath '([^']+)'/)?.[1];
      if (menu) return { service, menu };
    } catch { /* elemento de otro proceso */ }
  }
  throw new Error("No se encontró el icono de bandeja de Maski en StatusNotifierWatcher");
}
function trayItems(tray) {
  const layout = gdbus(["--dest", tray.service, "--object-path", tray.menu, "--method", "com.canonical.dbusmenu.GetLayout", "--", "0", "-1", "[]"]);
  return [...layout.matchAll(/\((\d+), \{([^}]*)\}/g)].map(([, id, properties]) => ({
    id: Number(id), label: properties.match(/'label': <'([^']*)'>/)?.[1]?.replaceAll("_", "") ?? "",
    enabled: !/'enabled': <false>/.test(properties), checked: /'toggle-state': <1>/.test(properties),
  }));
}
function trayClick(tray, label) {
  const item = trayItems(tray).find((entry) => entry.label === label);
  if (!item) throw new Error(`La bandeja no muestra «${label}»: ${trayItems(tray).map((entry) => entry.label).join(" | ")}`);
  if (!item.enabled) throw new Error(`«${label}» está deshabilitado en la bandeja`);
  gdbus(["--dest", tray.service, "--object-path", tray.menu, "--method", "com.canonical.dbusmenu.Event",
    String(item.id), "clicked", "<int32 0>", "0"]);
}

// ---------- WebDriver ----------

async function wd(method, url, body) {
  const response = await fetch(`http://127.0.0.1:${driverPort}${url}`, {
    method, headers: { "content-type": "application/json" }, body: body ? JSON.stringify(body) : undefined,
  });
  const json = await response.json();
  if (!response.ok) throw new Error(`${method} ${url}: ${json.value?.message ?? JSON.stringify(json)}`);
  return json.value;
}

// Helpers instalados en la página; usan IPC real (`__TAURI_INTERNALS__`).
const pageHelpers = `
if (!window.__mv) {
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const counts = {};
  const nativeFetch = window.fetch.bind(window);
  window.fetch = (input, init) => {
    const url = typeof input === "string" ? input : input.url;
    const match = /^(?:ipc:\\/\\/localhost|http:\\/\\/ipc\\.localhost)\\/([^?]+)/.exec(url);
    if (match) counts[decodeURIComponent(match[1])] = (counts[decodeURIComponent(match[1])] ?? 0) + 1;
    return nativeFetch(input, init);
  };
  const violations = [];
  document.addEventListener("securitypolicyviolation", (event) => violations.push({ directive: event.violatedDirective, blocked: event.blockedURI }));
  window.__mv = {
    counts, violations, sleep,
    invoke: (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args),
    button(text) { return [...document.querySelectorAll("button")].find((button) => button.textContent.trim().includes(text) || button.getAttribute("aria-label")?.includes(text)); },
    tab(name) { return [...document.querySelectorAll("[role=tab]")].find((tab) => tab.textContent === name); },
    setSelect(select, value) {
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(select, value);
      select.dispatchEvent(new Event("change", { bubbles: true }));
    },
    async state() { return (await window.__TAURI_INTERNALS__.invoke("get_engine_status")).state; },
    async until(predicate, timeout = 30000, interval = 50) {
      const deadline = performance.now() + timeout;
      while (performance.now() < deadline) { if (await predicate()) return true; await sleep(interval); }
      return false;
    },
    // Retraso máximo de un temporizador de 20 ms: bloqueo del hilo principal.
    probe() {
      const lates = []; let last = performance.now();
      const id = setInterval(() => { const now = performance.now(); lates.push(now - last - 20); last = now; }, 20);
      return () => { clearInterval(id); return lates; };
    },
    async selectTab(name) {
      await this.until(() => this.tab(name), 10000, 5);
      const tab = this.tab(name); const start = performance.now(); tab.click();
      await this.until(() => tab.getAttribute("aria-selected") === "true"
        && document.getElementById("settings-panel")?.getAttribute("aria-labelledby") === tab.id, 5000, 1);
      return performance.now() - start;
    },
    async statusLatency() { const start = performance.now(); await this.state(); return performance.now() - start; },
    // Navega y consulta el estado mientras dura una operación; devuelve sus latencias.
    async exercise(done, timeout = 60000) {
      const stop = this.probe(); const tabs = []; const status = []; const names = ["Recorte", "Cámara", "Fondo"];
      const deadline = performance.now() + timeout; let index = 0;
      while (!(await done()) && performance.now() < deadline) {
        tabs.push(await this.selectTab(names[index++ % 3]));
        status.push(await this.statusLatency());
        await sleep(60);
      }
      return { tabs, status, lates: stop(), timedOut: performance.now() >= deadline };
    },
  };
}`;

async function launch({ env = {}, prepare, args = [] } = {}) {
  const dirs = Object.fromEntries(["data", "config", "cache", "downloads"].map((name) => [name, path.join(work, name)]));
  for (const directory of Object.values(dirs)) fs.mkdirSync(directory, { recursive: true });
  fs.writeFileSync(path.join(dirs.config, "user-dirs.dirs"), `XDG_DOWNLOAD_DIR="${dirs.downloads}"\n`);
  // Una respuesta HTML cacheada antes de un cambio de cabeceras puede conservar la CSP anterior.
  for (const cache of ["WebKitCache", "CacheStorage"]) fs.rmSync(path.join(dirs.data, "cl.brandonhc.maski", cache), { recursive: true, force: true });
  prepare?.(dirs);
  if (processesWithExe(binary).length) throw new Error("Ya hay otro proceso de este binario");
  const driver = spawn("WebKitWebDriver", [`--port=${driverPort}`], {
    env: {
      ...process.env, TAURI_WEBVIEW_AUTOMATION: "true", XDG_DATA_HOME: dirs.data, XDG_CONFIG_HOME: dirs.config,
      XDG_CACHE_HOME: dirs.cache, GDK_BACKEND: "x11", WEBKIT_DISABLE_DMABUF_RENDERER: "1", NO_PROXY: "127.0.0.1,localhost", ...env,
    },
    stdio: ["ignore", "ignore", "pipe"],
  });
  const stderr = [];
  driver.stderr.on("data", (chunk) => stderr.push(chunk.toString()));
  for (let attempt = 0; attempt < 50; attempt++) {
    try { await wd("GET", "/status"); break; } catch { await sleep(100); }
  }
  const launchedAt = performance.now();
  const session = await wd("POST", "/session", {
    capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary, args } } },
  });
  const id = session.sessionId;
  fs.writeFileSync(path.join(work, "webdriver-session.json"), JSON.stringify({ id, driverPort }));
  await wd("POST", `/session/${id}/timeouts`, { script: 300000 });
  const pids = processesWithExe(binary);
  if (pids.length !== 1) throw new Error(`Se esperaba un proceso de Maski y hay ${pids.length}`);
  const app = {
    id, pid: pids[0], dirs, driver, stderr, launchedAt,
    exec: (body, ...args) => wd("POST", `/session/${id}/execute/sync`, { script: `${pageHelpers}\n${body}`, args }),
    async run(body, ...args) {
      const result = await wd("POST", `/session/${id}/execute/async`, {
        script: `${pageHelpers}\nconst done = arguments[arguments.length - 1];\n(async () => { ${body} })().then(done, (error) => done({ __error: String(error) + " " + String(error && error.stack) }));`, args,
      });
      if (result && typeof result === "object" && "__error" in result) throw new Error(`Script de página: ${result.__error}`);
      return result;
    },
    async alert(accept = true) {
      for (let attempt = 0; attempt < 100; attempt++) {
        try {
          const text = await wd("GET", `/session/${id}/alert/text`);
          await wd("POST", `/session/${id}/alert/${accept ? "accept" : "dismiss"}`, {});
          return text;
        } catch { await sleep(50); }
      }
      throw new Error("No apareció el diálogo esperado");
    },
    // El icono se registra en StatusNotifierWatcher de forma asíncrona tras abrir la ventana.
    async tray() {
      for (let attempt = 0; ; attempt++) {
        try { return trayMenu(app.pid); } catch (error) { if (attempt >= 75) throw error; await sleep(200); }
      }
    },
    expectViolations: false,
    async close() {
      if (!app.expectViolations) {
        try {
          const violations = await app.exec("return __mv.violations;");
          check("Sin infracciones CSP durante la sesión", violations.length === 0, JSON.stringify(violations));
        } catch (error) { log(`No se pudieron leer las infracciones CSP: ${error.message}`); }
      }
      try {
        const state = await app.run("return await __mv.state();");
        if (state === "running" || state === "starting") {
          await app.run("await __mv.invoke('stop_engine'); return true;");
        }
      } catch (error) { log(`No se pudo detener el motor antes de cerrar: ${error.message}`); }
      try { await wd("DELETE", `/session/${id}`); } catch { /* ya cerrado */ }
      for (let attempt = 0; attempt < 50 && processesWithExe(binary).length; attempt++) await sleep(100);
      for (const pid of processesWithExe(binary)) process.kill(pid, "SIGTERM");
      driver.kill("SIGTERM");
      await new Promise((resolve) => driver.exitCode !== null ? resolve() : driver.once("exit", resolve));
      for (let attempt = 0; attempt < 100 && runningMaski().length; attempt++) await sleep(100);
    },
  };
  return app;
}

async function waitReady(app, { camera: needsCamera = true } = {}) {
  // Sin cámara virtual o sin modelo se abre la guía de primer uso.
  await app.run(`
    await __mv.until(() => { const refresh = document.querySelector('button[aria-label="Actualizar todo"]'); return refresh && !refresh.disabled; }, 120000);
    __mv.button("Saltar por ahora")?.click();
    return true;`);
  const ready = await app.run(`
    return await __mv.until(() => {
      const refresh = document.querySelector('button[aria-label="Actualizar todo"]');
      const start = __mv.button("Encender");
      return refresh && !refresh.disabled && (!${needsCamera} || (start && !start.disabled && /Formatos:/.test(document.body.innerText)));
    }, 120000);`);
  if (!ready) throw new Error("La interfaz no quedó lista");
  return (performance.now() - app.launchedAt) / 1000;
}

async function windowVisible(app) {
  return app.run("return await __mv.invoke('plugin:window|is_visible', { label: 'main' });");
}
async function engineState(app) {
  return app.run("return await __mv.state();");
}
async function waitEngine(app, expected, timeout = 30000) {
  return app.run(`return await __mv.until(async () => (await __mv.state()) === ${JSON.stringify(expected)}, ${timeout});`);
}

// ---------- Escenarios ----------

async function engineScenario() {
  requireIdleHardware();
  const before = cameraControls();
  log(`Controles iniciales: ${controlsText(before)}`);
  const app = await launch();
  try {
    log(`Interfaz lista en ${(await waitReady(app)).toFixed(1)} s (pid ${app.pid}, RSS ${rssKiB(app.pid)} KiB)`);
    await app.exec("return true;");
    // Se crea oculta y `setup` la muestra salvo con `--bandeja`.
    check("Sin --bandeja la ventana se muestra al abrir", await windowVisible(app));
    const start = await app.run(`
      for (const key of Object.keys(__mv.counts)) delete __mv.counts[key];
      const button = __mv.button("Encender");
      const started = performance.now();
      button.click(); button.click();
      const disabledAfterClick = button.disabled;
      await __mv.sleep(0); button.click();
      const metrics = await __mv.exercise(async () => ["running", "error"].includes(await __mv.state()));
      return { ...metrics, disabledAfterClick, seconds: (performance.now() - started) / 1000, state: await __mv.state(), counts: { ...__mv.counts } };`);
    check("Inicio desde la ventana llega a running", start.state === "running", `${start.seconds.toFixed(2)} s`);
    check("El botón se deshabilita tras el primer clic", start.disabledAfterClick);
    check("Tres clics producen una sola petición start_engine", start.counts.start_engine === 1, JSON.stringify(start.counts));
    log(`Durante el inicio · pestañas ${summary(start.tabs)} · get_engine_status ${summary(start.status)} · retraso de temporizador ${summary(start.lates)}`);
    check("La pestaña responde durante el inicio (max < 250 ms)", Math.max(...start.tabs) < 250);
    // Un pipeline abre una vez la salida; la webcam suma el stream y los guardias de controles.
    check("Un solo pipeline: una apertura de la salida", descriptorsTo(app.pid, output) === 1 && descriptorsTo(app.pid, camera) <= 3,
      `salida ${descriptorsTo(app.pid, output)}, webcam ${descriptorsTo(app.pid, camera)} (stream y guardias de controles)`);
    await sleep(3000);
    const preview = await app.exec("const image = document.querySelector('img.effect-preview'); return { width: image.naturalWidth, src: (image.getAttribute('src') ?? '').slice(0, 22) };");
    check("La vista previa nativa se dibuja", preview.width > 0, `${preview.width}px ${preview.src}`);
    // QUERYCAP de exclusive_caps abre la salida en sólo escritura: no debe parecer un consumidor.
    const virtualCamera = await app.run(`
      const samples = [];
      for (let index = 0; index < 20; index++) {
        const system = await __mv.invoke("get_system_status");
        const engine = await __mv.invoke("get_engine_status");
        samples.push([system.virtualCameraDevice, system.virtualCameraExclusiveCaps, engine.consumerConnected]);
        await __mv.sleep(100);
      }
      return { samples, pill: document.querySelector(".diagnostics > summary").textContent };`);
    check("Salida «Maski Virtual Camera» con exclusive_caps; consultarla no simula consumidores",
      virtualCamera.samples.every(([device, exclusive, consumer]) => device === output && exclusive === true && consumer === false) && !/cámara virtual|Chrome/.test(virtualCamera.pill),
      JSON.stringify(virtualCamera.samples[0]));

    // Cambio de modelo en vivo con navegación simultánea.
    const models = await app.run("return (await __mv.invoke('list_models')).filter((model) => model.available && model.compatible).map((model) => model.id);");
    await app.run("await __mv.selectTab('Recorte'); return true;");
    const current = await app.exec("return document.querySelector('.model-selector select')?.value ?? null;");
    for (const target of [models.find((model) => model !== current), current].filter(Boolean)) {
      const swap = await app.run(`
        const select = document.querySelector('.model-selector select');
        for (const key of Object.keys(__mv.counts)) delete __mv.counts[key];
        const started = performance.now();
        __mv.setSelect(select, ${JSON.stringify(target)});
        const lockedDuringSwap = select.disabled;
        const stop = __mv.probe(); const status = [];
        await __mv.until(async () => { status.push(await __mv.statusLatency()); return !select.disabled && select.value === ${JSON.stringify(target)}; }, 60000, 30);
        return { seconds: (performance.now() - started) / 1000, lates: stop(), status, lockedDuringSwap, counts: { ...__mv.counts }, state: await __mv.state() };`);
      check(`Cambio en vivo a ${target}`, swap.state === "running" && swap.counts.select_model === 1,
        `${swap.seconds.toFixed(2)} s · bloqueado ${swap.lockedDuringSwap} · estado ${summary(swap.status)} · temporizador ${summary(swap.lates)}`);
    }

    const stop = await app.run(`
      const button = __mv.button("Apagar");
      for (const key of Object.keys(__mv.counts)) delete __mv.counts[key];
      const started = performance.now();
      button.click(); button.click();
      const metrics = await __mv.exercise(async () => (await __mv.state()) === "idle");
      return { ...metrics, seconds: (performance.now() - started) / 1000, counts: { ...__mv.counts } };`);
    check("Detención desde la ventana", stop.counts.stop_engine === 1, `${stop.seconds.toFixed(2)} s · pestañas ${summary(stop.tabs)} · temporizador ${summary(stop.lates)}`);
    await sleep(500);
    check("Tras detener: webcam libre y la salida en reposo", nodesFree(app.pid));
    const after = cameraControls();
    check("Controles de la webcam restaurados", JSON.stringify(after) === JSON.stringify(before), controlsText(after));
  } finally { await app.close(); }
}

async function cyclesScenario() {
  requireIdleHardware();
  const before = cameraControls();
  const cycles = Number(process.env.MASKI_NATIVE_CYCLES ?? 20);
  const app = await launch();
  try {
    await waitReady(app);
    const tray = await app.tray();
    log(`Bandeja: ${tray.service} ${tray.menu} · ${trayItems(tray).map((item) => item.label).join(" | ")}`);
    // Muestrea continuamente cuántas veces abre Maski la webcam y la salida.
    let maxOpeners = 0;
    const openerSampler = setInterval(() => {
      maxOpeners = Math.max(maxOpeners, descriptorsTo(app.pid, output));
    }, 25);
    const stable = () => app.run(`
      let last = ""; let since = performance.now();
      await __mv.until(async () => {
        const state = await __mv.state();
        if (state !== last) { last = state; since = performance.now(); }
        return ["running", "idle", "error"].includes(state) && performance.now() - since > 1500;
      }, 60000, 100);
      return last;`);
    const consistent = async (expected) => {
      const ui = await app.exec("return { start: !!__mv.button('Encender'), stop: !!__mv.button('Apagar') };");
      const items = trayItems(tray);
      return expected === "running" ? ui.stop && items.some((item) => item.label === "Apagar" && item.enabled)
        : ui.start && items.some((item) => item.label === "Encender" && item.enabled);
    };
    const rss = [];
    let failures = 0;
    // Ventana→bandeja, bandeja→ventana, ventana→ventana, bandeja→bandeja y ambos a la vez al iniciar.
    const patterns = [["window", "tray"], ["tray", "window"], ["window", "window"], ["tray", "tray"], ["both", "window"]];
    for (let cycle = 1; cycle <= cycles; cycle++) {
      const [startBy, stopBy] = patterns[(cycle - 1) % patterns.length];
      maxOpeners = 0;
      const startedAt = performance.now();
      if (startBy === "both") {
        const item = trayItems(tray).find((entry) => entry.label === "Encender");
        spawn("gdbus", ["call", "--session", "--dest", tray.service, "--object-path", tray.menu, "--method",
          "com.canonical.dbusmenu.Event", String(item.id), "clicked", "<int32 0>", "0"], { stdio: "ignore" });
        await app.exec("const button = __mv.button('Encender'); if (button && !button.disabled) button.click(); return true;");
      } else if (startBy === "window") await app.exec("__mv.button('Encender').click(); return true;");
      else trayClick(tray, "Encender");
      const afterStart = await stable();
      const startSeconds = (performance.now() - startedAt) / 1000;
      const openers = { camera: descriptorsTo(app.pid, camera), output: descriptorsTo(app.pid, output), others: processesUsing(camera).filter((pid) => pid !== app.pid) };
      const startConsistent = await consistent(afterStart);
      const stoppedAt = performance.now();
      if (afterStart === "running") {
        if (stopBy === "window") await app.exec("__mv.button('Apagar').click(); return true;");
        else trayClick(tray, "Apagar");
      }
      const afterStop = await stable();
      await sleep(200);
      const free = nodesFree(app.pid);
      const stopConsistent = await consistent(afterStop);
      rss.push(rssKiB(app.pid));
      const expectedStart = startBy === "both" ? ["running", "idle"].includes(afterStart) : afterStart === "running";
      const ok = expectedStart && afterStop === "idle" && free && startConsistent && stopConsistent && maxOpeners <= 1
        && (afterStart !== "running" || (openers.camera >= 1 && openers.camera <= 3 && openers.output === 1)) && openers.others.length === 0;
      if (!ok) failures++;
      log(`Ciclo ${String(cycle).padStart(2)} ${startBy}→${stopBy}: ${ok ? "ok" : "FALLA"} · tras iniciar ${afterStart} (${startSeconds.toFixed(2)} s, UI/bandeja ${startConsistent ? "coherentes" : "INCOHERENTES"}) · tras detener ${afterStop} (${((performance.now() - stoppedAt) / 1000).toFixed(2)} s) · webcam/salida ${openers.camera}/${openers.output}, máximo de salida ${maxOpeners} · nodos libres ${free} · RSS ${rss.at(-1)} KiB · hilos ${threads(app.pid)} · fds ${openDescriptors(app.pid)}`);
    }
    clearInterval(openerSampler);
    check(`${cycles} ciclos ventana/bandeja sin pipeline duplicado ni estado atascado`, failures === 0, `${failures} fallos`);
    log(`RSS por ciclo: primero ${rss[0]} KiB, último ${rss.at(-1)} KiB, variación ${rss.at(-1) - rss[0]} KiB, máximo ${Math.max(...rss)} KiB`);
    const after = cameraControls();
    check("Controles restaurados tras los ciclos", JSON.stringify(after) === JSON.stringify(before), controlsText(after));
  } finally { await app.close(); }
}

async function errorsScenario() {
  requireIdleHardware();
  const before = cameraControls();
  const app = await launch();
  let holder;
  try {
    await waitReady(app);
    // Otro proceso retiene la webcam: falla la apertura directa y también el respaldo FFmpeg.
    holder = spawn("ffmpeg", ["-v", "error", "-f", "v4l2", "-input_format", "mjpeg", "-video_size", "1280x720", "-i", camera, "-f", "null", "-"], { stdio: "ignore" });
    const held = await new Promise((resolve) => {
      const deadline = Date.now() + 10000;
      const poll = () => processesUsing(camera).includes(holder.pid) ? resolve(true) : Date.now() > deadline ? resolve(false) : setTimeout(poll, 100);
      poll();
    });
    check("La webcam queda retenida por otro proceso", held);
    await sleep(1500);
    const failed = await app.run(`
      const started = performance.now();
      __mv.button("Encender").click();
      const metrics = await __mv.exercise(async () => !__mv.button("Espera…") && ["error", "idle"].includes(await __mv.state()), 60000);
      await __mv.sleep(300);
      return { ...metrics, seconds: (performance.now() - started) / 1000, state: await __mv.state(),
        alert: document.querySelector('.preview-message.is-error')?.textContent ?? "", errors: await __mv.invoke("get_recent_errors") };`);
    check("El error de inicio se informa sin dejar una transición atascada", ["error", "idle"].includes(failed.state) && failed.alert.length > 0,
      `${failed.seconds.toFixed(2)} s · estado ${failed.state} · «${failed.alert.slice(0, 160)}»`);
    const lastError = failed.errors.at(-1)?.message ?? "";
    log(`Último error registrado: ${lastError.slice(0, 400)}`);
    check("El diagnóstico conserva el detalle de FFmpeg", /ffmpeg|FFmpeg|busy|ocupad/i.test(lastError));
    const report = JSON.parse(fs.readFileSync(await exportDiagnosticsUi(app), "utf8"));
    check("El desplegable y el JSON exportado muestran el error de FFmpeg",
      /FFmpeg/.test(app.lastShownError) && report.recentErrors.some((entry) => /FFmpeg/.test(entry.message)),
      `${report.recentErrors.length} errores en el JSON · desplegable «${app.lastShownError.slice(0, 80)}»`);
    const orphans = childrenOf(app.pid).filter((child) => child.comm === "ffmpeg");
    check("Sin procesos FFmpeg huérfanos de Maski", orphans.length === 0, orphans.map((child) => child.pid).join(", "));
    check("Tras el error, Maski suelta la webcam y la salida vuelve al reposo", descriptorsTo(app.pid, camera) === 0 && descriptorsTo(app.pid, output) === 1,
      `webcam ${descriptorsTo(app.pid, camera)}, salida ${descriptorsTo(app.pid, output)}`);
    holder.kill("SIGINT");
    await new Promise((resolve) => holder.exitCode !== null ? resolve() : holder.once("exit", resolve));
    holder = undefined;
    await sleep(500);
    const midway = cameraControls();
    check("Controles restaurados tras el error", JSON.stringify(midway) === JSON.stringify(before), controlsText(midway));
    const recovered = await app.run(`
      await __mv.until(() => __mv.button("Encender") && !__mv.button("Encender").disabled, 10000);
      __mv.button("Encender").click();
      await __mv.until(async () => ["running", "error"].includes(await __mv.state()), 30000);
      return await __mv.state();`);
    check("Se vuelve a iniciar con la webcam libre", recovered === "running");
    await app.run("__mv.button('Apagar').click(); return await __mv.until(async () => (await __mv.state()) === 'idle');");
    await sleep(500);
    check("Al final: webcam libre y la salida en reposo", nodesFree(app.pid));
    const after = cameraControls();
    check("Controles restaurados al final", JSON.stringify(after) === JSON.stringify(before), controlsText(after));
  } finally {
    holder?.kill("SIGINT");
    await app.close();
  }
}

// Pulsa «Exportar diagnóstico» en el desplegable y devuelve la ruta mostrada.
async function exportDiagnosticsUi(app) {
  const saved = await app.run(`
    const details = document.querySelector("details.diagnostics");
    if (!details.open) details.querySelector("summary").click();
    await __mv.until(() => __mv.button("Exportar diagnóstico") && !__mv.button("Exportar diagnóstico").disabled, 5000);
    const previous = document.querySelector('.diagnostics-popover [role=status]')?.textContent ?? "";
    __mv.button("Exportar diagnóstico").click();
    await __mv.until(() => { const status = document.querySelector('.diagnostics-popover [role=status]')?.textContent ?? ""; return status && status !== previous; }, 10000);
    const shown = document.querySelector('.diagnostics-popover .diagnostics-error')?.textContent ?? "";
    details.querySelector("summary").click();
    return { path: document.querySelector('.diagnostics-popover [role=status]')?.textContent ?? "", shown };`);
  app.lastShownError = saved.shown;
  return saved.path.replace(/^Guardado en /, "");
}

async function diagnosticsScenario() {
  requireIdleHardware();
  const app = await launch();
  try {
    await waitReady(app);
    await app.run(`__mv.button("Encender").click(); return await __mv.until(async () => (await __mv.state()) === "running");`);
    await sleep(4000);
    const existing = new Set(fs.readdirSync(app.dirs.downloads));
    const paths = [];
    for (let attempt = 0; attempt < 2; attempt++) {
      paths.push(await exportDiagnosticsUi(app));
      await sleep(1100);
    }
    const created = fs.readdirSync(app.dirs.downloads).filter((name) => !existing.has(name));
    check("Dos exportaciones crean dos archivos distintos en Descargas", created.length === 2 && paths[0] !== paths[1], created.join(", "));
    for (const file of paths) {
      const report = JSON.parse(fs.readFileSync(file, "utf8"));
      const keys = Object.keys(report);
      const engine = report.engine ?? {};
      const inference = engine.latency?.inference;
      check(`Informe ${path.basename(file)} legible`, path.dirname(file) === app.dirs.downloads && keys.length > 0,
        `claves ${keys.join(", ")} · estado ${engine.state} · FPS ${engine.fps} · inferencia p50 ${inference?.p50Ms?.toFixed?.(1)} ms · errores ${report.recentErrors?.length}`);
    }
  } finally { await app.close(); }
}

// Proxy CONNECT local: corta la primera descarga del asset para simular un fallo de red
// y limita su ancho de banda para observar el progreso y la navegación.
function startCuttingProxy(cutAfterBytes, bytesPerSecond) {
  const state = { connections: [], cut: false };
  const server = net.createServer((client) => {
    // La cabecera CONNECT puede llegar fragmentada o junto con el inicio de TLS.
    let head = Buffer.alloc(0);
    const onHead = (chunk) => {
      head = Buffer.concat([head, chunk]);
      const end = head.indexOf("\r\n\r\n");
      if (end < 0) return;
      client.off("data", onHead);
      tunnel(head.subarray(0, end).toString(), head.subarray(end + 4));
    };
    client.on("data", onHead);
    const tunnel = (request, rest) => {
      const match = /^CONNECT ([^:\s]+):(\d+)/.exec(request);
      if (!match) { client.end("HTTP/1.1 405 Method Not Allowed\r\n\r\n"); return; }
      const [, host, port] = match;
      const entry = { host, bytes: 0 };
      state.connections.push(entry);
      const upstream = net.connect(Number(port), host, () => {
        client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
        if (rest.length) upstream.write(rest);
      });
      const asset = !/^github\.com$/.test(host);
      const cutThis = !state.cut && asset;
      const opened = performance.now();
      upstream.on("data", (chunk) => {
        entry.bytes += chunk.length;
        if (cutThis && entry.bytes > cutAfterBytes) {
          state.cut = true;
          entry.cutAt = entry.bytes;
          upstream.destroy(); client.destroy();
          return;
        }
        client.write(chunk);
        const ahead = entry.bytes - bytesPerSecond * (performance.now() - opened) / 1000;
        if (asset && ahead > 0) { upstream.pause(); setTimeout(() => upstream.resume(), ahead / bytesPerSecond * 1000); }
      });
      client.on("data", (chunk) => upstream.write(chunk));
      for (const socket of [client, upstream]) {
        socket.on("error", () => { client.destroy(); upstream.destroy(); });
        socket.on("close", () => { client.destroy(); upstream.destroy(); });
      }
    };
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve({ server, state, port: server.address().port })));
}

async function downloadScenario() {
  const registry = JSON.parse(fs.readFileSync(path.join(root, "models/registry.json"), "utf8")).models;
  const proxy = await startCuttingProxy(Number(process.env.MASKI_NATIVE_CUT_BYTES ?? 4 * 1024 * 1024),
    Number(process.env.MASKI_NATIVE_RATE ?? 2 * 1024 * 1024));
  // Directorios con el nombre de cada modelo impiden copiar los modelos del repositorio al iniciar.
  const placeholders = [];
  const app = await launch({
    env: { HTTPS_PROXY: `http://127.0.0.1:${proxy.port}` },
    prepare: (dirs) => {
      const models = path.join(dirs.data, "cl.brandonhc.maski/models");
      fs.rmSync(models, { recursive: true, force: true });
      fs.mkdirSync(models, { recursive: true });
      for (const file of [...registry.map((model) => model.file), "model.json"]) {
        fs.mkdirSync(path.join(models, file));
        placeholders.push(path.join(models, file));
      }
    },
  });
  try {
    await waitReady(app, { camera: false });
    for (const placeholder of placeholders) fs.rmdirSync(placeholder);
    const models = path.join(app.dirs.data, "cl.brandonhc.maski/models");
    await app.run("await __mv.selectTab('Recorte'); return true;");
    const label = await app.exec("return __mv.button('Descargar')?.textContent ?? null;");
    check("La interfaz ofrece descargar un modelo", Boolean(label), label ?? "");
    const target = registry.find((model) => label?.includes(model.name));
    const attempts = [];
    for (let attempt = 1; attempt <= 2; attempt++) {
      await app.exec("setTimeout(() => __mv.button('Descargar').click(), 0); return true;");
      const license = await app.alert(true);
      log(`Intento ${attempt}: licencia aceptada («${license.split("\n")[0]}»)`);
      const progress = await app.run(`
        const samples = []; const tabs = []; const started = performance.now(); let lastSwitch = started;
        const stop = __mv.probe();
        while (performance.now() - started < 600000) {
          const button = __mv.button("Descargando y verificando") ?? __mv.button("Descargar");
          const busy = /Descargando y verificando/.test(button?.textContent ?? "");
          const bar = document.querySelector('progress[aria-label="Progreso de descarga del modelo"]');
          if (bar) samples.push({ t: performance.now() - started, value: Number(bar.value), max: Number(bar.max), text: bar.nextElementSibling?.textContent ?? "" });
          if (!busy && performance.now() - started > 500) break;
          if (performance.now() - lastSwitch > 700) { tabs.push(await __mv.selectTab("Fondo")); tabs.push(await __mv.selectTab("Recorte")); lastSwitch = performance.now(); }
          await __mv.sleep(100);
        }
        return { samples, tabs, lates: stop(), seconds: (performance.now() - started) / 1000,
          error: document.querySelector('.model-selector [role=alert]')?.textContent ?? "",
          selected: document.querySelector('.model-selector select')?.value };`);
      const values = progress.samples.map((sample) => sample.value);
      const monotonic = values.every((value, index) => index === 0 || value >= values[index - 1]);
      const verifying = progress.samples.some((sample) => /Verificando/.test(sample.text));
      attempts.push(progress);
      log(`Intento ${attempt}: ${progress.seconds.toFixed(1)} s · ${progress.samples.length} muestras · último ${progress.samples.at(-1)?.text ?? "—"} · verificación visible ${verifying} · error «${progress.error}» · pestañas ${summary(progress.tabs)} · temporizador ${summary(progress.lates)}`);
      check(`Intento ${attempt}: progreso de bytes creciente`, progress.samples.length > 3 && monotonic && progress.samples.some((sample) => sample.value > 0 && sample.max === target.sizeBytes));
      const leftovers = fs.readdirSync(models).filter((name) => name.endsWith(".part"));
      if (attempt === 1) {
        const cut = proxy.state.connections.find((entry) => entry.cutAt);
        check("El proxy corta la primera descarga", Boolean(cut), cut ? `${cut.host} tras ${cut.cutAt} bytes` : "");
        check("El fallo de red se muestra y no deja archivos", progress.error.length > 0 && leftovers.length === 0 && !fs.existsSync(path.join(models, target.file)),
          `«${progress.error.slice(0, 160)}» · temporales ${leftovers.length}`);
      } else {
        const file = path.join(models, target.file);
        const digest = fs.existsSync(file) ? sha256(file) : "";
        check("La segunda descarga verifica tamaño y SHA-256", digest === target.sha256 && fs.statSync(file).size === target.sizeBytes && leftovers.length === 0,
          `${digest.slice(0, 16)}… · seleccionado ${progress.selected}`);
        check("El modelo descargado queda seleccionado", progress.selected === target.id && !progress.error);
      }
    }
    log(`Conexiones del proxy: ${proxy.state.connections.map((entry) => `${entry.host} ${entry.bytes} B${entry.cutAt ? " (cortada)" : ""}`).join(" · ")}`);
  } finally {
    await app.close();
    proxy.server.close();
  }
}

// `backgrounds` es la raíz: la biblioteca anterior que Maski reparte al abrir,
// las subidas de video y `migracion.log`; cada uso tiene su carpeta.
function libraryPaths(dirs) {
  const backgrounds = path.join(dirs.data, "cl.brandonhc.maski/backgrounds");
  const habitual = path.join(backgrounds, "habitual");
  const standby = path.join(backgrounds, "espera");
  return { backgrounds, habitual, standby, thumbnails: path.join(habitual, "thumbnails"), standbyThumbnails: path.join(standby, "thumbnails"),
    legacyThumbnails: path.join(backgrounds, "thumbnails"), migrationLog: path.join(backgrounds, "migracion.log"), imports: path.join(work, "imports") };
}
const fixture = (name) => /^1[67]000000\d{5}-/.test(name);
const originals = (directory) => fs.existsSync(directory) ? fs.readdirSync(directory).filter((name) => /\.(png|jpe?g|webp)$/.test(name)).sort() : [];

async function libraryScenario() {
  requireIdleHardware();
  const count = Number(process.env.MASKI_NATIVE_LIBRARY ?? 200);
  const fresh = { data: path.join(work, "data") };
  const paths = libraryPaths(fresh);
  if (process.env.MASKI_NATIVE_KEEP_LIBRARY !== "1") {
    fs.rmSync(paths.backgrounds, { recursive: true, force: true });
    fs.rmSync(paths.imports, { recursive: true, force: true });
    const generation = performance.now();
    execFileSync("python3", [path.join(import.meta.dirname, "fixtures.py"), paths.backgrounds, paths.imports, String(count)], { stdio: "inherit" });
    const bytes = originals(paths.backgrounds).reduce((total, name) => total + fs.statSync(path.join(paths.backgrounds, name)).size, 0);
    log(`Biblioteca aislada con el formato anterior: ${originals(paths.backgrounds).length} originales en la raíz, ${(bytes / 1024 / 1024).toFixed(0)} MiB, sin miniaturas (${((performance.now() - generation) / 1000).toFixed(1)} s)`);
  }
  else {
    // Repite las dos migraciones: los originales vuelven a la raíz, sin
    // miniaturas, registro ni fondos importados en pasadas anteriores.
    for (const library of [paths.habitual, paths.standby].filter((directory) => fs.existsSync(directory))) {
      for (const name of originals(library).filter(fixture)) fs.renameSync(path.join(library, name), path.join(paths.backgrounds, name));
      fs.rmSync(library, { recursive: true, force: true });
    }
    fs.rmSync(paths.legacyThumbnails, { recursive: true, force: true });
    fs.rmSync(paths.migrationLog, { force: true });
    for (const name of originals(paths.backgrounds).filter((entry) => !fixture(entry))) fs.rmSync(path.join(paths.backgrounds, name));
  }
  const sourceDigests = Object.fromEntries(originals(paths.backgrounds).map((name) => [name, sha256(path.join(paths.backgrounds, name))]));
  const before = cameraControls();

  // Primera apertura: reparto en las dos bibliotecas y miniaturas.
  let app = await launch();
  try {
    const firstProbe = app.exec("return true;");
    await firstProbe;
    const migration = await app.run(`
      const stop = __mv.probe(); const tabs = []; const status = []; const started = performance.now();
      const refresh = () => document.querySelector('button[aria-label="Actualizar todo"]');
      const controls = () => document.querySelector('.origin-button') && __mv.button("Encender") && !__mv.button("Encender").disabled;
      const ready = () => controls() && refresh() && !refresh().disabled;
      let controlsSeconds = null;
      while (!ready()) {
        if (controlsSeconds === null && controls()) controlsSeconds = (performance.now() - started) / 1000;
        tabs.push(await __mv.selectTab(["Recorte", "Cámara", "Fondo"][tabs.length % 3]));
        status.push(await __mv.statusLatency());
        await __mv.sleep(100);
        if (performance.now() - started > 600000) break;
      }
      return { tabs, status, lates: stop(), seconds: (performance.now() - started) / 1000, controlsSeconds: controlsSeconds ?? (performance.now() - started) / 1000,
        startEnabled: !!__mv.button("Encender") && !__mv.button("Encender").disabled };`);
    const readySeconds = (performance.now() - app.launchedAt) / 1000;
    const thumbnails = fs.readdirSync(paths.thumbnails).filter((name) => name.endsWith(".png"));
    // Ningún perfil del arnés elige fondo de espera: todo va a la habitual.
    const migrationLog = fs.existsSync(paths.migrationLog) ? fs.readFileSync(paths.migrationLog, "utf8") : "";
    check("La migración lleva la biblioteca anterior a habitual/", originals(paths.backgrounds).length === 0
      && originals(paths.habitual).length === count && originals(paths.standby).length === 0 && !fs.existsSync(paths.legacyThumbnails)
      && migrationLog.includes(`Fin: ${count} fondos movidos, 0 enlazados y 0 en la raíz`), migrationLog.trim().split("\n").at(-1));
    log(`Primera apertura: controles de cámara listos ${migration.controlsSeconds.toFixed(1)} s y biblioteca ${migration.seconds.toFixed(1)} s tras abrir la página (${readySeconds.toFixed(1)} s desde el lanzamiento) · miniaturas ${thumbnails.length}/${count} · pestañas ${summary(migration.tabs)} · get_engine_status ${summary(migration.status)} · temporizador ${summary(migration.lates)} · RSS ${rssKiB(app.pid)} KiB`);
    check("La migración crea una miniatura por original", thumbnails.length === count);
    const listed = await app.run(`
      const durations = [];
      for (let index = 0; index < 5; index++) { const started = performance.now(); await __mv.invoke("list_background_images", { library: "background" }); durations.push(performance.now() - started); }
      const assets = await __mv.invoke("list_background_images", { library: "background" });
      return { durations, ids: assets.map((asset) => asset.id), names: assets.slice(0, 3).map((asset) => asset.name) };`);
    log(`Listados siguientes: ${summary(listed.durations)}`);
    check("Los ids conservan los nombres originales", JSON.stringify([...listed.ids].sort()) === JSON.stringify(Object.keys(sourceDigests)));
    check("Originales intactos tras la migración", Object.entries(sourceDigests).every(([name, digest]) => sha256(path.join(paths.habitual, name)) === digest));

    // Miniaturas de cover: campo sin bandas rojas y círculo sin deformar.
    for (const [name, field] of [["cuadrado", [0, 160, 0]], ["vertical", [0, 160, 200]], ["panoramica", [120, 0, 200]]]) {
      const id = listed.ids.find((entry) => entry.endsWith(`-${name}.png`));
      const thumbnail = path.join(paths.thumbnails, `${id}.png`);
      const corners = pixelsOf(thumbnail, [[2, 2], [317, 2], [2, 177], [317, 177], [160, 2], [160, 177], [2, 90], [317, 90]]);
      const geometry = JSON.parse(execFileSync("python3", ["-c",
        "import sys,json\nimport numpy as np\nfrom PIL import Image\na=np.asarray(Image.open(sys.argv[1]).convert('RGB')).astype(int)\nb=(a[:,:,2]>180)&(a[:,:,0]<80)&(a[:,:,1]<80)\nys,xs=np.nonzero(b)\nprint(json.dumps({'size':Image.open(sys.argv[1]).size,'w':int(xs.max()-xs.min()+1),'h':int(ys.max()-ys.min()+1),'cx':float(xs.mean()),'cy':float(ys.mean())}))",
        thumbnail], { encoding: "utf8" }));
      const round = Math.abs(geometry.w / geometry.h - 1) < 0.06;
      check(`Miniatura cover de ${name}`, corners.every((pixel) => near(pixel, field)) && round && geometry.size[0] === 320 && geometry.size[1] === 180,
        `bordes ${JSON.stringify(corners.slice(0, 2))} · círculo ${geometry.w}×${geometry.h} en (${geometry.cx.toFixed(0)}, ${geometry.cy.toFixed(0)})`);
    }

    // Importación binaria desde el input real del frontend.
    await app.run(`
      await __mv.selectTab("Fondo");
      return await __mv.until(() => !!__mv.button("Importar imagen o video"), 5000);`);
    const imported = [];
    for (const file of ["fondo con espacios ñandú.png", "foto café.jpg", "textura árbol.webp", "corrupta.png", "enorme.png"]) {
      const bytes = fs.readFileSync(path.join(paths.imports, file));
      const listing = originals(paths.habitual);
      const thumbs = fs.readdirSync(paths.thumbnails).length;
      const outcome = await app.run(`
        const [name, base64, type] = arguments;
        const binary = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
        const input = document.querySelector('input[type=file]');
        const transfer = new DataTransfer();
        transfer.items.add(new File([binary], name, { type }));
        input.files = transfer.files;
        const tiles = document.querySelectorAll('.background-tile').length;
        const started = performance.now();
        input.dispatchEvent(new Event("change", { bubbles: true }));
        await __mv.until(() => !__mv.button("Copiando…"), 30000, 5);
        const error = document.querySelector('.background-section [role=alert]')?.textContent ?? "";
        const active = document.querySelector('.background-item.active');
        const image = active?.querySelector('img');
        if (image && !error) { image.loading = "eager"; await __mv.until(() => image.complete, 5000, 10); }
        return { ms: performance.now() - started, error, added: document.querySelectorAll('.background-tile').length - tiles,
          activeTitle: active?.title ?? "", thumbnailWidth: image?.naturalWidth ?? 0, counts: { ...__mv.counts } };`,
      file, bytes.toString("base64"), file.endsWith(".png") ? "image/png" : file.endsWith(".jpg") ? "image/jpeg" : "image/webp");
      const added = originals(paths.habitual).filter((name) => !listing.includes(name));
      const shouldFail = file === "corrupta.png" || file === "enorme.png";
      if (shouldFail) {
        check(`Importar ${file} (${(bytes.length / 1024 / 1024).toFixed(1)} MiB) se rechaza sin archivos parciales`,
          outcome.error.length > 0 && added.length === 0 && fs.readdirSync(paths.thumbnails).length === thumbs, `«${outcome.error}» · ${outcome.ms.toFixed(0)} ms`);
      } else {
        const stored = added[0] ? fs.readFileSync(path.join(paths.habitual, added[0])) : Buffer.alloc(0);
        check(`Importar ${file}`, !outcome.error && added.length === 1 && stored.equals(bytes) && outcome.thumbnailWidth === 320 && fs.existsSync(path.join(paths.thumbnails, `${added[0]}.png`)),
          `${added[0]} · título «${outcome.activeTitle}» · miniatura ${outcome.thumbnailWidth}px · ${outcome.ms.toFixed(0)} ms`);
        imported.push({ file, id: added[0], title: outcome.activeTitle });
      }
    }

    // Eliminar el primer importado (la confirmación es un diálogo nativo).
    const victim = imported[0];
    const deleteButton = `[...document.querySelectorAll('.selected-background button')].find((button) => button.title === ${JSON.stringify(`Eliminar ${victim?.title}`)})`;
    // Sólo se puede eliminar el fondo elegido.
    await app.run(`
      [...document.querySelectorAll('.background-item')].find((button) => button.title === ${JSON.stringify(victim?.title)}).click();
      return await __mv.until(() => ${deleteButton}, 5000);`);
    await app.exec(`setTimeout(() => ${deleteButton}.click(), 0); return true;`);
    const question = await app.alert(true);
    await app.run(`return await __mv.until(() => !${deleteButton}, 10000);`);
    check("Eliminar un fondo borra original y miniatura", Boolean(victim?.id) && !fs.existsSync(path.join(paths.habitual, victim.id)) && !fs.existsSync(path.join(paths.thumbnails, `${victim.id}.png`)), `«${question}»`);

    // Biblioteca de espera por IPC: el botón abriría el selector de archivos del sistema.
    const standbyFile = "foto café.jpg";
    const standbyBytes = fs.readFileSync(path.join(paths.imports, standbyFile));
    const standby = await app.run(`
      const [base64, name] = arguments;
      const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
      const asset = await window.__TAURI_INTERNALS__.invoke("save_background_image", bytes, { headers: { "x-maski-file-name": encodeURIComponent(name), "x-maski-library": "standby" } });
      const thumbnail = await new Promise((resolve) => {
        const image = new Image(); image.onload = () => resolve(image.naturalWidth); image.onerror = () => resolve(0);
        image.src = window.__TAURI_INTERNALS__.convertFileSrc(asset.thumbnailPath); setTimeout(() => resolve(-1), 5000);
      });
      const ids = async (library) => (await __mv.invoke("list_background_images", { library })).map((item) => item.id);
      let crossDelete = "borrado";
      try { await __mv.invoke("delete_background_image", { backgroundId: asset.id, library: "background" }); } catch (error) { crossDelete = String(error); }
      return { id: asset.id, thumbnail, inStandby: (await ids("standby")).includes(asset.id), inHabitual: (await ids("background")).includes(asset.id), crossDelete };`,
    standbyBytes.toString("base64"), standbyFile);
    check("Importar en espera guarda sólo en espera/ y su miniatura carga por assets", standby.inStandby && !standby.inHabitual
      && fs.readFileSync(path.join(paths.standby, standby.id)).equals(standbyBytes) && fs.existsSync(path.join(paths.standbyThumbnails, `${standby.id}.png`))
      && standby.thumbnail === 320, JSON.stringify(standby));
    check("La biblioteca habitual no borra un fondo de espera", standby.crossDelete !== "borrado" && fs.existsSync(path.join(paths.standby, standby.id)), standby.crossDelete);
    await app.run(`await __mv.invoke("delete_background_image", { backgroundId: arguments[0], library: "standby" }); return true;`, standby.id);
    check("Eliminar en espera borra original y miniatura", !fs.existsSync(path.join(paths.standby, standby.id)) && !fs.existsSync(path.join(paths.standbyThumbnails, `${standby.id}.png`)));

    // Con el motor activo: cover en la salida, cambios rápidos, sliders y RSS.
    const rssSamples = [];
    const sampler = setInterval(() => rssSamples.push(rssKiB(app.pid)), 500);
    await app.run(`__mv.button("Encender").click(); return await __mv.until(async () => (await __mv.state()) === "running");`);
    await sleep(2000);
    const rssRunning = rssKiB(app.pid);
    const select = (name) => app.run(`
      const tile = [...document.querySelectorAll('.background-item')].find((button) => button.title === ${JSON.stringify(name)});
      tile.scrollIntoView(); tile.click(); return tile.getAttribute('aria-pressed');`);
    for (const [name, field] of [["cuadrado", [0, 160, 0]], ["vertical", [0, 160, 200]], ["panoramica", [120, 0, 200]]]) {
      await select(name);
      await sleep(1500);
      const frame = captureOutputFrame(path.join(work, `salida-${name}.png`));
      const top = pixelsOf(frame, [[20, 20], [1260, 20], [640, 20]]);
      check(`Salida cover de ${name}`, top.every((pixel) => near(pixel, field, 45)), `esquinas superiores ${JSON.stringify(top)}`);
    }
    // Cambios rápidos: la última selección debe ganar.
    const rapid = await app.run(`
      const names = ["cuadrado", "vertical", "panoramica", "vertical", "cuadrado", "panoramica", "vertical"];
      const started = performance.now(); const stop = __mv.probe();
      for (const name of names) { [...document.querySelectorAll('.background-item')].find((button) => button.title === name).click(); await __mv.sleep(15); }
      await __mv.sleep(1500);
      return { ms: performance.now() - started, lates: stop(), active: document.querySelector('.background-item.active')?.title };`);
    const rapidFrame = captureOutputFrame(path.join(work, "salida-rapida.png"));
    const rapidTop = pixelsOf(rapidFrame, [[20, 20], [1260, 20]]);
    check("Cambios rápidos aplican la última selección", rapid.active === "vertical" && rapidTop.every((pixel) => near(pixel, [0, 160, 200], 45)),
      `activa ${rapid.active} · ${JSON.stringify(rapidTop)} · temporizador ${summary(rapid.lates)}`);
    // Mover sliders conserva el fondo.
    await app.run(`
      await __mv.selectTab("Recorte");
      __mv.button("Ajuste fino").click();
      await __mv.until(() => document.querySelector("#fine-tuning"), 5000);
      for (const value of [30, 80, 50]) {
        for (const slider of document.querySelectorAll('#settings-panel input[type=range]')) {
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(slider, String(value));
          slider.dispatchEvent(new Event("input", { bubbles: true })); slider.dispatchEvent(new Event("change", { bubbles: true }));
          await __mv.sleep(40);
        }
      }
      await __mv.selectTab("Fondo");
      return true;`);
    await sleep(1500);
    const sliderTop = pixelsOf(captureOutputFrame(path.join(work, "salida-sliders.png")), [[20, 20], [1260, 20]]);
    check("Mover sliders conserva el fondo", sliderTop.every((pixel) => near(pixel, [0, 160, 200], 45)), JSON.stringify(sliderTop));

    // Recorrido amplio de la biblioteca: RSS y respuesta.
    const switches = Number(process.env.MASKI_NATIVE_SWITCHES ?? 60);
    const sweep = await app.run(`
      const tiles = [...document.querySelectorAll('.background-item[title]')];
      const stop = __mv.probe(); const clicks = []; const started = performance.now();
      for (let index = 0; index < ${switches}; index++) {
        const tile = tiles[(index * 7) % tiles.length]; tile.scrollIntoView();
        const at = performance.now(); tile.click();
        await __mv.until(() => tile.getAttribute("aria-pressed") === "true", 2000, 1);
        clicks.push(performance.now() - at);
        await __mv.sleep(250);
      }
      return { seconds: (performance.now() - started) / 1000, clicks, lates: stop(), distinct: new Set(Array.from({ length: ${switches} }, (_, index) => (index * 7) % tiles.length)).size };`);
    await sleep(3000);
    clearInterval(sampler);
    const engine = await app.run("return await __mv.invoke('get_engine_status');");
    const series = rssSamples.filter((_, index) => index % 10 === 0).map((value) => Math.round(value / 1024));
    log(`Serie RSS cada 5 s (MiB): ${series.join(" ")}`);
    log(`Recorrido: ${switches} cambios sobre ${sweep.distinct} fondos en ${sweep.seconds.toFixed(1)} s · clic ${summary(sweep.clicks)} · temporizador ${summary(sweep.lates)} · ${engine.fps} FPS · composición p50/p95 ${engine.latency.compose?.p50Ms?.toFixed(1)}/${engine.latency.compose?.p95Ms?.toFixed(1)} ms`);
    log(`RSS: con motor ${rssRunning} KiB · máximo ${Math.max(...rssSamples)} KiB · final ${rssSamples.at(-1)} KiB · variación final ${rssSamples.at(-1) - rssRunning} KiB`);
    check("El motor sigue activo tras el recorrido", engine.state === "running");
    await app.run("__mv.button('Apagar').click(); return await __mv.until(async () => (await __mv.state()) === 'idle');");
  } finally {
    await app.close();
    // Los fotogramas de la salida incluyen a la persona frente a la webcam.
    if (process.env.MASKI_NATIVE_KEEP_FRAMES !== "1") {
      for (const name of fs.readdirSync(work).filter((entry) => entry.startsWith("salida-"))) fs.rmSync(path.join(work, name));
    }
  }
  await sleep(500);
  check("Nodos libres tras la biblioteca", nodesFree());
  const after = cameraControls();
  check("Controles restaurados tras la biblioteca", JSON.stringify(after) === JSON.stringify(before), controlsText(after));

  // Segunda apertura: sin volver a decodificar originales ni migrar.
  const mtimes = Object.fromEntries(fs.readdirSync(paths.thumbnails).map((name) => [name, fs.statSync(path.join(paths.thumbnails, name)).mtimeMs]));
  const migrationLogBytes = fs.statSync(paths.migrationLog).size;
  app = await launch();
  try {
    const ready = await waitReady(app, { camera: false });
    const listed = await app.run(`
      const durations = [];
      for (let index = 0; index < 5; index++) { const started = performance.now(); await __mv.invoke("list_background_images", { library: "background" }); durations.push(performance.now() - started); }
      return { durations, ids: (await __mv.invoke("list_background_images", { library: "background" })).map((asset) => asset.id) };`);
    const unchanged = Object.entries(mtimes).every(([name, mtime]) => fs.statSync(path.join(paths.thumbnails, name)).mtimeMs === mtime);
    log(`Segunda apertura: interfaz ${ready.toFixed(1)} s · listados ${summary(listed.durations)} · RSS ${rssKiB(app.pid)} KiB`);
    check("La segunda apertura no regenera miniaturas", unchanged);
    check("La segunda apertura no vuelve a migrar", fs.statSync(paths.migrationLog).size === migrationLogBytes);
    check("El fondo eliminado no reaparece al reiniciar", !listed.ids.some((id) => /espacios/.test(id)) && listed.ids.length === originals(paths.habitual).length);
  } finally { await app.close(); }
}

async function cspScenario() {
  const app = await launch();
  app.expectViolations = true;
  try {
    await waitReady(app, { camera: false });
    const paths = libraryPaths(app.dirs);
    const thumbnail = fs.existsSync(paths.thumbnails) ? fs.readdirSync(paths.thumbnails).find((name) => name.endsWith(".png")) : null;
    const original = fs.existsSync(paths.habitual) ? originals(paths.habitual)[0] : null;
    const result = await app.run(`
      const [thumbnail, original] = arguments;
      const load = (src) => new Promise((resolve) => { const image = new Image(); image.onload = () => resolve("carga"); image.onerror = () => resolve("bloqueada"); image.src = src; setTimeout(() => resolve("sin respuesta"), 5000); });
      const before = __mv.violations.length;
      const styled = getComputedStyle(document.querySelector(".app-shell")).display;
      const scripts = [...document.scripts].map((script) => script.src || "inline");
      const convert = (file) => window.__TAURI_INTERNALS__.convertFileSrc(file);
      const ipc = (await __mv.invoke("get_system_status")).platform;
      const local = await load("/brand/maski-simbolo.png");
      const thumb = thumbnail ? await load(convert(thumbnail)) : "sin miniatura";
      const outsideScope = original ? await load(convert(original)) : "sin original";
      const system = await load(convert(arguments[2]));
      const remote = await load("https://example.com/maski.png");
      let fetchRemote; try { await fetch("https://example.com/"); fetchRemote = "permitido"; } catch { fetchRemote = "bloqueado"; }
      let evalResult; try { eval("1"); evalResult = "permitido"; } catch { evalResult = "bloqueado"; }
      await __mv.sleep(300);
      return { styled, scripts, ipc, local, thumb, outsideScope, system, remote, fetchRemote, evalResult,
        newViolations: __mv.violations.slice(before), earlier: __mv.violations.slice(0, before) };`,
      thumbnail ? path.join(paths.thumbnails, thumbnail) : null, original ? path.join(paths.habitual, original) : null,
      path.join(root, "public/brand/maski-simbolo.png"));
    log(`CSP: ${JSON.stringify({ ...result, newViolations: result.newViolations.length })}`);
    check("Scripts y estilos locales cargan", result.styled === "grid" && result.scripts.every((src) => src.startsWith("tauri://localhost/")));
    check("IPC nativo funciona bajo la CSP", typeof result.ipc === "string" && result.ipc.length > 0, result.ipc);
    check("Imagen local y miniatura cargan", result.local === "carga" && result.thumb === "carga");
    check("El protocolo de assets rechaza el original fuera de thumbnails", result.outsideScope === "bloqueada");
    check("El protocolo de assets rechaza archivos del sistema", result.system === "bloqueada");
    check("Imagen y fetch remotos bloqueados; eval bloqueado", result.remote === "bloqueada" && result.fetchRemote === "bloqueado" && result.evalResult === "bloqueado");
    const remoteViolations = result.newViolations.filter((violation) => /example\.com|eval/.test(violation.blocked));
    check("Las infracciones esperadas se reportan (control positivo)", remoteViolations.length >= 2, JSON.stringify(result.newViolations));
    const unexpected = result.newViolations.filter((violation) => !/example\.com|eval/.test(violation.blocked));
    check("Sin infracciones CSP inesperadas", unexpected.length === 0 && result.earlier.length === 0, JSON.stringify([...result.earlier, ...unexpected]));
  } finally { await app.close(); }
}

// Matriz de compatibilidad: Google Chrome del sistema, con un perfil temporal,
// abre la salida por WebRTC. Con el motor detenido ya la lista y recibe la
// imagen de espera del reposo; con esa misma pista abierta, Iniciar pasa al
// color publicado y Detener vuelve a la espera sin cortarla. En marcha mide la
// detección del consumidor al abrir y al cerrar.
async function browsersScenario() {
  requireIdleHardware();
  const before = cameraControls();
  const { chromium } = await import("@playwright/test");
  const http = await import("node:http");
  const server = http.createServer((_, response) => response.end("<!doctype html><video autoplay muted playsinline></video>"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const pageUrl = `http://127.0.0.1:${server.address().port}/`;
  const color = [32, 192, 64];
  // Sin fondo de espera elegido, el reposo publica el oscuro #171923.
  const standbyColor = [23, 25, 35];
  const app = await launch();
  try {
    await waitReady(app);
    // El fondo habitual de color no se ve en reposo. Chrome lee la salida
    // desde antes de Iniciar con el formato del reposo (sin perfiles,
    // 1280×720 a 30 FPS): con otro, el inicio se rechazaría.
    const idle = await app.run(`
      await __mv.selectTab("Fondo");
      __mv.button("Color").click();
      await __mv.until(() => document.querySelector(".color-swatches input[type=color]"), 5000);
      const input = document.querySelector(".color-swatches input[type=color]");
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, "#20c040");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await __mv.selectTab("Cámara");
      const [resolution, fps] = document.querySelectorAll(".video-format select");
      __mv.setSelect(resolution, "1280x720");
      __mv.setSelect(fps, "30");
      await __mv.until(async () => (await __mv.invoke("get_engine_status")).idleOutput, 10000);
      const engine = await __mv.invoke("get_engine_status");
      return { resolution: resolution.value, fps: fps.value, state: engine.state, idleOutput: engine.idleOutput, message: engine.message };`);
    check("Detenido: la cámara virtual queda en reposo", idle.state === "idle" && idle.idleOutput && nodesFree(app.pid),
      `«${idle.message}» · descriptores de la salida ${descriptorsTo(app.pid, output)}`);
    check("El perfil del arnés usa el formato del reposo", idle.resolution === "1280x720" && idle.fps === "30", `${idle.resolution} a ${idle.fps} FPS`);
    const status = () => app.run("return await __mv.invoke('get_engine_status');");
    const consumer = async () => (await status()).consumerConnected;
    const until = async (predicate, timeout = 5000) => {
      const started = performance.now();
      while (performance.now() - started < timeout) { if (await predicate()) return performance.now(); await sleep(10); }
      return null;
    };
    const start = () => app.run(`
      await __mv.until(() => __mv.button("Encender") && !__mv.button("Encender").disabled, 10000);
      __mv.button("Encender").click();
      return await __mv.until(async () => ["running", "error"].includes(await __mv.state()), 60000);`);
    const stop = () => app.run("__mv.button('Apagar').click(); return await __mv.until(async () => (await __mv.state()) === 'idle');");
    // Firefox sólo expone sus cámaras tras conceder permiso a una y guarda la
    // lista por pestaña; elegir la salida en su diálogo es una prueba manual.
    const browsers = [
      ["Google Chrome", () => chromium.launch({ channel: "chrome", args: ["--use-fake-ui-for-media-stream"] })],
    ];
    for (const [name, open] of browsers) {
      const browser = await open();
      log(`${name} ${browser.version()} con perfil temporal`);
      try {
        const page = await browser.newPage();
        await page.goto(pageUrl);
        // Sin permiso concedido Firefox no expone etiquetas, así que se abre
        // cada dispositivo para leer la etiqueta de su pista.
        const listed = await page.evaluate(async () => {
          const probe = await navigator.mediaDevices.getUserMedia({ video: true }).catch((error) => error);
          if (probe instanceof MediaStream) probe.getTracks().forEach((track) => track.stop());
          const devices = [];
          for (const device of (await navigator.mediaDevices.enumerateDevices()).filter((entry) => entry.kind === "videoinput")) {
            let label = device.label;
            if (!label && device.deviceId) {
              const stream = await navigator.mediaDevices.getUserMedia({ video: { deviceId: { exact: device.deviceId } } }).catch(() => null);
              label = stream?.getVideoTracks()[0].label ?? "";
              stream?.getTracks().forEach((track) => track.stop());
            }
            devices.push({ id: device.deviceId, label });
          }
          return { devices, probe: probe instanceof MediaStream ? "" : String(probe) };
        });
        await sleep(1500);
        const target = listed.devices.find((device) => device.label.includes("Maski Virtual Camera"));
        check(`${name} lista «Maski Virtual Camera» con el motor detenido`, Boolean(target),
          `${listed.devices.map((device) => device.label || "(sin etiqueta)").join(" | ")}${listed.probe ? ` · cámara predeterminada: ${listed.probe}` : ""}`);
        if (!target) continue;
        const openStream = () => page.evaluate(async (deviceId) => {
          const stream = await navigator.mediaDevices.getUserMedia({ video: { deviceId: { exact: deviceId }, width: { ideal: 1280 }, height: { ideal: 720 } } });
          window.__stream = stream;
          window.__ended = false;
          stream.getVideoTracks()[0].addEventListener("ended", () => { window.__ended = true; });
          const video = document.querySelector("video");
          video.srcObject = stream;
          await video.play();
          return stream.getVideoTracks()[0].getSettings();
        }, target.id);
        const closeStream = () => page.evaluate(() => { window.__stream.getTracks().forEach((track) => track.stop()); document.querySelector("video").srcObject = null; });
        // Frames de la pista abierta durante `ms`, las esquinas superiores del
        // último y si la pista sigue viva. Sin frames termina a los 2 s.
        const sample = (ms = 3000) => page.evaluate(async (ms) => {
          const video = document.querySelector("video");
          let frames = 0; const started = performance.now();
          await new Promise((resolve) => {
            const count = () => { frames++; if (performance.now() - started < ms) video.requestVideoFrameCallback(count); else resolve(); };
            video.requestVideoFrameCallback(count);
            setTimeout(resolve, ms + 2000);
          });
          const canvas = document.createElement("canvas");
          canvas.width = video.videoWidth; canvas.height = video.videoHeight;
          const context = canvas.getContext("2d");
          context.drawImage(video, 0, 0);
          const pixel = (x, y) => [...context.getImageData(x, y, 1, 1).data.slice(0, 3)];
          return { fps: frames / ((performance.now() - started) / 1000), size: [video.videoWidth, video.videoHeight],
            corners: [pixel(20, 20), pixel(video.videoWidth - 20, 20)],
            live: window.__stream.getVideoTracks()[0].readyState === "live" && !window.__ended };
        }, ms);
        // Hasta 10 s a que la misma pista muestre `expected`.
        const showing = async (expected, tolerance) => {
          const started = performance.now();
          let frame;
          while (performance.now() - started < 10000) {
            frame = await sample(250);
            if (frame.corners.every((pixel) => near(pixel, expected, tolerance))) return { ...frame, ms: performance.now() - started };
          }
          return { ...frame, ms: null };
        };

        // En reposo: la imagen de espera, y Maski lo cuenta como una llamada.
        let settings = await openStream();
        const resting = await sample();
        const restingConsumer = await until(consumer);
        const restingMessage = (await status()).message;
        check(`${name} recibe la imagen de espera en reposo`, resting.corners.every((pixel) => near(pixel, standbyColor, 30)) && resting.fps > 5,
          `${resting.size.join("×")} · ${resting.fps.toFixed(1)} FPS · esquinas ${JSON.stringify(resting.corners)} · ajustes ${settings.width}×${settings.height}@${settings.frameRate}`);
        check(`En reposo, Maski ve a ${name} como una llamada`, restingConsumer !== null && restingMessage.includes("una llamada ve la imagen de espera"), `«${restingMessage}»`);
        // Con la misma pista abierta, Iniciar y Detener no la cortan.
        await start();
        const running = await showing(color, 45);
        const runningStatus = await status();
        check(`Con ${name} leyendo, Iniciar pasa al color publicado en la misma pista`, runningStatus.state === "running" && running.ms !== null && running.live,
          `${runningStatus.state} · «${runningStatus.message}» · ${running.ms?.toFixed(0) ?? "sin cambio en"} ms · esquinas ${JSON.stringify(running.corners)} · descriptores de la salida ${descriptorsTo(app.pid, output)}`);
        if (runningStatus.state === "running") await stop();
        const stopped = await showing(standbyColor, 30);
        check(`Detener vuelve a la imagen de espera y la pista de ${name} sigue viva`, stopped.ms !== null && stopped.live
          && descriptorsTo(app.pid, camera) === 0 && descriptorsTo(app.pid, output) === 1,
          `${stopped.ms?.toFixed(0) ?? "sin cambio en"} ms · esquinas ${JSON.stringify(stopped.corners)} · webcam/salida ${descriptorsTo(app.pid, camera)}/${descriptorsTo(app.pid, output)}`);
        await closeStream();
        await until(async () => (await consumer()) === false);

        // En marcha: la detección del consumidor al abrir y al cerrar.
        await start();
        await sleep(2000);
        // Referencia: el descriptor del navegador sobre la salida, visto en /proc (~17 ms por escaneo).
        const browserReading = () => processesUsing(output).some((pid) => pid !== app.pid);
        const opens = []; const closes = []; let frame;
        for (let round = 0; round < 5; round++) {
          const opening = openStream();
          const fdOpened = await until(browserReading);
          const consumerOn = await until(async () => (await consumer()) === true);
          settings = await opening;
          if (round === 0) frame = await sample();
          else await sleep(1200);
          await closeStream();
          const fdClosed = await until(() => !browserReading());
          const consumerOff = await until(async () => (await consumer()) === false);
          opens.push(fdOpened !== null && consumerOn !== null ? consumerOn - fdOpened : NaN);
          closes.push(fdClosed !== null && consumerOff !== null ? consumerOff - fdClosed : NaN);
          await sleep(800);
        }
        check(`${name} recibe el fondo publicado`, frame.corners.every((pixel) => near(pixel, color, 45)) && frame.fps > 5,
          `${frame.size.join("×")} · ${frame.fps.toFixed(1)} FPS · esquinas ${JSON.stringify(frame.corners)} · ajustes ${settings.width}×${settings.height}@${settings.frameRate}`);
        check(`${name}: Maski marca el consumidor < 1 s tras abrir la salida`, opens.every((value) => value < 1000), summary(opens));
        check(`${name}: Maski vuelve a «En espera» < 1 s tras cerrarla`, closes.every((value) => value < 1000), summary(closes));
      } finally { await browser.close(); }
    }
    const running = (await engineState(app)) === "running";
    check("El motor sigue activo tras los navegadores", running);
    if (running) await stop();
  } finally {
    await app.close();
    server.close();
  }
  await sleep(500);
  check("Nodos libres tras los navegadores", nodesFree());
  const after = cameraControls();
  check("Controles restaurados tras los navegadores", JSON.stringify(after) === JSON.stringify(before), controlsText(after));
}

// Submenú «Perfil» de la bandeja por dbusmenu, con el motor detenido y en marcha.
async function trayScenario() {
  requireIdleHardware();
  const before = cameraControls();
  const color = [32, 192, 64];
  const frame = path.join(work, "salida-perfil-bandeja.png");
  // Sin los perfiles de otras ejecuciones: `library` cambia el fondo del
  // último y dos «Color & prueba» harían ambiguo el clic por nombre.
  const app = await launch({ prepare: (dirs) => fs.rmSync(path.join(dirs.config, "cl.brandonhc.maski/profiles.json"), { force: true }) });
  try {
    await waitReady(app);
    const tray = await app.tray();
    const until = async (predicate, timeout = 10000) => {
      const started = performance.now();
      while (performance.now() - started < timeout) { if (await predicate()) return true; await sleep(50); }
      return false;
    };
    // Al perfil predeterminado que guarda la ventana se suma otro con fondo de color.
    const store = await app.run(`
      await __mv.until(async () => (await __mv.invoke("get_preferences")).profiles.length === 1, 10000);
      const { profiles } = await __mv.invoke("get_preferences");
      if (profiles.length !== 1) throw new Error("Se esperaba sólo el perfil predeterminado y hay " + profiles.length);
      const base = profiles[0];
      return await __mv.invoke("save_profile", { profile: { ...base, id: "", name: "Color & prueba", mode: "color", color: "#20c040", source: "camera", expression: null } });`);
    const base = store.profiles.find((profile) => profile.mode !== "color");
    const colored = store.profiles.find((profile) => profile.mode === "color");
    const marked = () => trayItems(tray).filter((item) => [base.name, colored.name].includes(item.label) && item.checked).map((item) => item.label);
    const labels = () => trayItems(tray).map((item) => item.label);
    check("Submenús «Perfil» y «Origen» (antes «Fuente»)", labels().includes("Perfil") && labels().includes("Origen") && !labels().includes("Fuente"), labels().join(" | "));
    check("El submenú se rehace al guardar un perfil y marca el último",
      await until(() => JSON.stringify(marked()) === JSON.stringify([colored.name]) && labels().includes(base.name)), labels().join(" | "));
    const windowProfile = () => app.exec("return document.querySelector('.profile-chip[aria-pressed=true]')?.dataset.profile;");
    const chosen = async (profile) => until(async () => (await windowProfile()) === profile.id
      && (await app.run("return (await __mv.invoke('get_preferences')).lastProfileId;")) === profile.id
      && JSON.stringify(marked()) === JSON.stringify([profile.name]));

    // Detenido: queda elegido sin arrancar nada y la ventana no vuelve a cambiar la fuente.
    await app.exec("for (const key of Object.keys(__mv.counts)) delete __mv.counts[key]; return true;");
    trayClick(tray, base.name);
    check("Detenido: la bandeja elige el perfil y la ventana lo sigue", await chosen(base), `ventana ${await windowProfile()}`);
    await sleep(800);
    const idleCounts = await app.exec("return { ...__mv.counts };");
    check("Detenido: elegir no arranca el motor ni vuelve a aplicar la fuente", (await engineState(app)) === "idle" && nodesFree(app.pid)
      && !idleCounts.start_engine && !idleCounts.apply_profile_source && !idleCounts.set_source, JSON.stringify(idleCounts));

    // En marcha: en caliente, sin cerrar la cámara virtual.
    trayClick(tray, "Encender");
    check("Iniciar desde la bandeja con el perfil elegido", await until(async () => (await engineState(app)) === "running", 60000));
    const outputOpeners = new Set();
    const sampler = setInterval(() => outputOpeners.add(descriptorsTo(app.pid, output)), 25);
    await app.exec("for (const key of Object.keys(__mv.counts)) delete __mv.counts[key]; return true;");
    trayClick(tray, colored.name);
    const followed = await chosen(colored);
    await sleep(1500);
    clearInterval(sampler);
    const runningCounts = await app.exec("return { ...__mv.counts };");
    const corners = pixelsOf(captureOutputFrame(frame), [[20, 20], [1260, 20]]);
    check("En marcha: la ventana sigue al perfil y la salida publica su fondo", followed && corners.every((pixel) => near(pixel, color, 45)), JSON.stringify(corners));
    check("En marcha: sin reiniciar el motor ni cerrar la cámara virtual", (await engineState(app)) === "running"
      && JSON.stringify([...outputOpeners]) === "[1]" && !runningCounts.start_engine && !runningCounts.stop_engine,
      `aperturas de la salida ${[...outputOpeners].join("/")} · ${JSON.stringify(runningCounts)}`);
    trayClick(tray, "Apagar");
    check("Detener desde la bandeja", await until(async () => (await engineState(app)) === "idle", 30000));
  } finally {
    await app.close();
    if (process.env.MASKI_NATIVE_KEEP_FRAMES !== "1") fs.rmSync(frame, { force: true });
  }
  await sleep(500);
  check("Nodos libres tras la bandeja", nodesFree());
  const after = cameraControls();
  check("Controles restaurados tras la bandeja", JSON.stringify(after) === JSON.stringify(before), controlsText(after));
}

// `--bandeja`, como al iniciar sesión: la ventana queda oculta, con el icono en
// la bandeja y la cámara virtual en reposo; abrir Maski otra vez la muestra.
async function autostartScenario() {
  requireIdleHardware();
  const app = await launch({ args: ["--bandeja"] });
  try {
    const tray = await app.tray();
    const resting = await app.run("return await __mv.until(async () => (await __mv.invoke('get_engine_status')).idleOutput, 15000);");
    check("Con --bandeja la ventana queda oculta", (await windowVisible(app)) === false);
    check("Con --bandeja, el icono en la bandeja y la cámara virtual en reposo", resting && nodesFree(app.pid),
      `${trayItems(tray).map((item) => item.label).join(" | ")} · descriptores de la salida ${descriptorsTo(app.pid, output)}`);
    // La instancia única muestra la ventana y termina.
    const opener = spawn(binary, [], { env: { ...process.env, XDG_DATA_HOME: app.dirs.data, XDG_CONFIG_HOME: app.dirs.config, XDG_CACHE_HOME: app.dirs.cache }, stdio: "ignore" });
    await new Promise((resolve) => opener.once("exit", resolve));
    let shown = false;
    for (let attempt = 0; attempt < 50 && !shown; attempt++) { shown = await windowVisible(app); if (!shown) await sleep(100); }
    check("Abrir Maski otra vez muestra la ventana", shown && processesWithExe(binary).length === 1);
  } finally { await app.close(); }
}

// Desarrollo: binario de depuración con Vite en 127.0.0.1:1420, devCsp y HMR.
// Modifica temporalmente src/styles.css y restaura su contenido exacto.
async function hmrScenario() {
  const stylesheet = path.join(root, "src/styles.css");
  const original = fs.readFileSync(stylesheet);
  const vite = spawn("npm", ["run", "dev"], { cwd: root, stdio: "ignore", detached: true });
  let app;
  try {
    for (let attempt = 0; attempt < 100; attempt++) {
      try { await fetch("http://127.0.0.1:1420/"); break; } catch { await sleep(200); }
    }
    app = await launch();
    await waitReady(app, { camera: false });
    const loaded = await app.run(`
      window.__maskiNoReload = true;
      let evalResult; try { eval("1"); evalResult = "permitido"; } catch { evalResult = "bloqueado"; }
      let fetchRemote; try { await fetch("https://example.com/"); fetchRemote = "permitido"; } catch { fetchRemote = "bloqueado"; }
      const remoteImage = await new Promise((resolve) => { const image = new Image(); image.onload = () => resolve("carga"); image.onerror = () => resolve("bloqueada"); image.src = "https://www.google.com/favicon.ico"; setTimeout(() => resolve("sin respuesta"), 5000); });
      await __mv.sleep(200);
      return { href: location.href, ipc: (await __mv.invoke("get_system_status")).platform, evalResult, fetchRemote, remoteImage,
        meta: document.querySelector('meta[http-equiv="Content-Security-Policy"]')?.content ?? null, violations: __mv.violations.slice(),
        styles: document.querySelectorAll("style").length, display: getComputedStyle(document.querySelector(".app-shell")).display };`);
    log(`Desarrollo: ${JSON.stringify(loaded)}`);
    check("Desarrollo carga desde Vite con IPC nativo", loaded.href.startsWith("http://127.0.0.1:1420") && loaded.ipc === "linux" && loaded.display === "grid");
    const expected = loaded.violations.filter((violation) => /google\.com|eval/.test(violation.blocked));
    check("devCsp se aplica: bloquea eval e imágenes remotas y lo reporta", loaded.evalResult === "bloqueado" && loaded.remoteImage === "bloqueada" && expected.length >= 2,
      JSON.stringify(loaded.violations));
    fs.writeFileSync(stylesheet, Buffer.concat([original, Buffer.from("\n.app-shell { --maski-hmr-probe: 1; }\n")]));
    const updated = await app.run(`
      const started = performance.now();
      const applied = await __mv.until(() => getComputedStyle(document.querySelector(".app-shell")).getPropertyValue("--maski-hmr-probe").trim() === "1", 15000, 50);
      return { applied, ms: performance.now() - started, noReload: window.__maskiNoReload === true };`);
    fs.writeFileSync(stylesheet, original);
    const reverted = await app.run(`return await __mv.until(() => getComputedStyle(document.querySelector(".app-shell")).getPropertyValue("--maski-hmr-probe").trim() === "", 15000, 50);`);
    check("HMR aplica y retira un cambio de estilos sin recargar", updated.applied && updated.noReload && reverted, `${updated.ms.toFixed(0)} ms`);
    const violations = await app.exec("return __mv.violations.filter((violation) => !/google\\.com|example\\.com|eval/.test(violation.blocked));");
    check("Sin infracciones de devCsp con Vite y HMR", violations.length === 0, JSON.stringify(violations));
    app.expectViolations = true;
  } finally {
    if (!fs.readFileSync(stylesheet).equals(original)) fs.writeFileSync(stylesheet, original);
    await app?.close();
    process.kill(-vite.pid, "SIGTERM");
  }
  check("src/styles.css queda intacto", fs.readFileSync(stylesheet).equals(original));
}

// Importación real por la UI y reproducción con ambas variantes. Las fuentes
// son archivos locales; la medición excluye su descarga y la subida por IPC.
async function videoScenario() {
  requireIdleHardware();
  const before = cameraControls();
  const inputs = [process.env.MASKI_NATIVE_VIDEO_1080, process.env.MASKI_NATIVE_VIDEO_4K];
  if (inputs.some((file) => !file || !fs.existsSync(file))) throw new Error("Define MASKI_NATIVE_VIDEO_1080 y MASKI_NATIVE_VIDEO_4K con videos de menos de 60 s");
  const app = await launch();
  const frames = [];
  try {
    await waitReady(app);
    await app.run(`
      await __mv.selectTab("Fondo");
      await __mv.until(() => document.querySelector('input[type=file]'));
      window.__videoProgress = [];
      const callback = window.__TAURI_INTERNALS__.transformCallback(({ payload }) => window.__videoProgress.push({ at: performance.now(), ...payload }));
      await __mv.invoke("plugin:event|listen", { event: "background-import-progress", target: { kind: "Any" }, handler: callback });
      return true;`);
    const paths = libraryPaths(app.dirs);
    const rejected = await app.run(`
      const transfer = new DataTransfer(); transfer.items.add(new File(["video corrupto"], "corrupto.mp4", { type: "video/mp4" }));
      const input = document.querySelector('input[type=file]'); input.files = transfer.files; input.dispatchEvent(new Event("change", { bubbles: true }));
      await __mv.until(() => document.querySelector('.background-section [role=alert]'), 5000);
      await __mv.until(() => !__mv.button("Importar imagen o video")?.disabled, 5000);
      return document.querySelector('.background-section [role=alert]')?.textContent;`);
    const temporaries = () => [paths.backgrounds, paths.habitual].some((directory) => fs.readdirSync(directory).some((name) => name.endsWith(".tmp")));
    check("Video corrupto rechazado sin subida ni temporales", Boolean(rejected) && fs.readdirSync(path.join(paths.backgrounds, "uploads")).length === 0
      && !temporaries(), rejected);
    for (const extension of ["gif", "webp"]) {
      const bytes = fs.readFileSync(path.join(root, `tests/fixtures/variable-delays.${extension}`));
      const imported = await app.run(`
        const [extension, base64] = arguments;
        const previous = (await __mv.invoke("list_background_images", { library: "background" })).map((asset) => asset.id);
        const transfer = new DataTransfer();
        transfer.items.add(new File([Uint8Array.from(atob(base64), (char) => char.charCodeAt(0))], "Animación." + extension, { type: "image/" + extension }));
        const input = document.querySelector('input[type=file]'); input.files = transfer.files;
        input.dispatchEvent(new Event("change", { bubbles: true }));
        const done = await __mv.until(async () => (await __mv.invoke("list_background_images", { library: "background" })).some((asset) => !previous.includes(asset.id)), 15000);
        const asset = (await __mv.invoke("list_background_images", { library: "background" })).find((asset) => !previous.includes(asset.id));
        await __mv.until(() => document.querySelector('.background-item.active img')?.src.includes(encodeURIComponent(asset?.id ?? "__missing__")));
        // WebDriver puede no activar lazy loading aunque la imagen esté visible.
        const thumbnail = document.querySelector('.background-item.active img');
        if (thumbnail) thumbnail.loading = "eager";
        document.querySelector('.background-item.active')?.scrollIntoView({ block: "nearest" });
        await __mv.until(() => document.querySelector('.background-item.active img')?.naturalWidth > 0, 5000);
        return { done, asset, thumbnail: document.querySelector('.background-item.active img')?.naturalWidth };`, extension, bytes.toString("base64"));
      check(`Importación nativa ${extension.toUpperCase()} animado con miniatura`, imported.done && imported.asset?.kind === "video" && imported.thumbnail === 320, JSON.stringify(imported));
      check(`Duración de ${extension.toUpperCase()} preservada`, Math.abs(imported.asset?.durationSeconds - 0.6) < 0.04);
    }
    for (const source of inputs) {
      const bytes = fs.readFileSync(source);
      const previous = await app.run("return (await __mv.invoke('list_background_images', { library: 'background' })).map((asset) => asset.id);");
      const outcome = await app.run(`
        const [name, base64, previous] = arguments;
        const transfer = new DataTransfer();
        transfer.items.add(new File([Uint8Array.from(atob(base64), (char) => char.charCodeAt(0))], name, { type: "video/mp4" }));
        const input = document.querySelector('input[type=file]'); input.files = transfer.files;
        const started = performance.now();
        input.dispatchEvent(new Event("change", { bubbles: true }));
        await __mv.sleep(20);
        const done = await __mv.until(() => __mv.button("Importar imagen o video") && !__mv.button("Importar imagen o video").disabled, 120000, 20);
        const asset = (await __mv.invoke("list_background_images", { library: "background" })).find((asset) => !previous.includes(asset.id));
        const imported = asset ? { asset, ms: performance.now() - started } : null;
        const progress = window.__videoProgress.filter((event) => event.uploadId === window.__videoProgress.at(-1)?.uploadId);
        const first = progress[0]; const last = progress.filter((event) => event.fraction === 1).at(-1);
        const error = document.querySelector('.background-section [role=alert]')?.textContent ?? "";
        await __mv.until(() => document.querySelector('.background-item.active img')?.src.includes(encodeURIComponent(asset?.id ?? "__missing__")));
        // WebDriver puede no activar lazy loading aunque la imagen esté visible.
        const thumbnail = document.querySelector('.background-item.active img');
        if (thumbnail) thumbnail.loading = "eager";
        document.querySelector('.background-item.active')?.scrollIntoView({ block: "nearest" });
        await __mv.until(() => document.querySelector('.background-item.active img')?.naturalWidth > 0, 5000);
        return { done, error, imported, progress: progress.map((event) => event.fraction), normalizingMs: last && first ? last.at - first.at : null,
          thumbnail: document.querySelector('.background-item.active img')?.naturalWidth,
          badge: document.querySelector('.background-item.active .video-badge')?.textContent };`, path.basename(source), bytes.toString("base64"), previous);
      check(`Importación nativa ${path.basename(source)}`, outcome.done && !outcome.error && outcome.imported?.asset.kind === "video", JSON.stringify(outcome));
      if (!outcome.imported) throw new Error(outcome.error || "Importación sin resultado");
      const { asset, ms } = outcome.imported;
      const dir = path.join(paths.habitual, asset.id);
      const manifest = JSON.parse(fs.readFileSync(path.join(dir, "video.json"), "utf8"));
      const sizes = manifest.variants.map((variant) => ({ ...variant, bytes: fs.statSync(path.join(dir, variant.file)).size }));
      log(`${path.basename(source)} · original ${bytes.length} bytes · normalización/sondeo ${outcome.normalizingMs?.toFixed(0)} ms · importación con copia ${ms.toFixed(0)} ms · variantes ${JSON.stringify(sizes)}`);
      // Como `video_import`: 720 y 1080 y, si el original supera 1920×1080, también él.
      const [sourceWidth, sourceHeight] = execFileSync("ffprobe", ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", source], { encoding: "utf8" }).trim().split(",").map(Number);
      const larger = sourceWidth > 1920 || sourceHeight > 1080;
      check(`${larger ? "Tres" : "Dos"} variantes, miniatura e insignia`, asset.videoHeights.slice(0, 2).join() === "720,1080" && asset.videoHeights.length === (larger ? 3 : 2)
        && outcome.thumbnail === 320 && Boolean(outcome.badge), `${sourceWidth}×${sourceHeight} · alturas ${asset.videoHeights.join(", ")}`);
      check("Progreso de normalización recibido", outcome.progress.length >= 2 && outcome.progress.includes(1));
      check("Subida y temporales retirados", fs.readdirSync(path.join(paths.backgrounds, "uploads")).length === 0 && !temporaries());
      for (const variant of sizes) {
        const encoded = JSON.parse(execFileSync("ffprobe", ["-v", "error", "-show_streams", "-of", "json", path.join(dir, variant.file)], { encoding: "utf8" }));
        check(`Variante ${variant.file} H.264 sin audio`, encoded.streams.length === 1 && encoded.streams[0].codec_name === "h264" && manifest.fps <= 30);
      }
    }
    if (process.env.MASKI_NATIVE_SCREENSHOT === "1") {
      fs.writeFileSync(path.join(work, "video-biblioteca.png"), Buffer.from(await wd("GET", `/session/${app.id}/screenshot`), "base64"));
    }
    await app.run(`
      await __mv.selectTab("Cámara");
      const fluidity = __mv.button("Mantener los FPS con poca luz"); if (fluidity.getAttribute("aria-checked") !== "true") fluidity.click();
      await __mv.selectTab("Fondo"); await __mv.sleep(300);
      __mv.button("Encender").click();
      return await __mv.until(async () => (await __mv.state()) === "running", 30000);`);
    for (const resolution of ["720", "1080", "auto"]) {
      await app.run(`
        const select = [...document.querySelectorAll('.selected-background select')][0];
        __mv.setSelect(select, arguments[0]);
        return await __mv.until(async () => (await __mv.invoke("get_preferences")).profiles.some((profile) => profile.videoResolution === arguments[0]), 5000);`, resolution);
      await sleep(3000);
      const decoders = childrenOf(app.pid).filter((child) => child.comm === "ffmpeg");
      const commands = decoders.map((child) => fs.readFileSync(`/proc/${child.pid}/cmdline`, "utf8").replaceAll("\0", " "));
      const expected = resolution === "1080" ? "1080.mp4" : "720.mp4";
      check(`Selector ${resolution} cambia el decodificador`, commands.length === 1 && commands[0].includes(`/${expected}`), commands.join(" | "));
      const engine = await app.run("return await __mv.invoke('get_engine_status');");
      check(`Reproducción ${resolution} conserva el motor y la vista previa`, engine.state === "running" && engine.fps >= 27 && (await app.exec("return document.querySelector('img.effect-preview').naturalWidth;")) > 0, `${engine.fps} FPS · ${engine.backend}`);
      const frame = path.join(work, `salida-video-${resolution}.png`); frames.push(frame);
      captureOutputFrame(frame);
      const points = [[20, 20], [1260, 20], [20, 700], [1260, 700]];
      const pixels = pixelsOf(frame, points);
      check(`Salida ${resolution} contiene el video`, pixels.some((pixel) => pixel.some((channel) => channel > 20)), JSON.stringify(pixels));
    }
    const first = path.join(work, "salida-movimiento-1.png"); frames.push(first); captureOutputFrame(first);
    await sleep(2000);
    const second = path.join(work, "salida-movimiento-2.png"); frames.push(second); captureOutputFrame(second);
    const movement = Number(execFileSync("python3", ["-c", "from PIL import Image,ImageChops,ImageStat\nimport sys\na=Image.open(sys.argv[1]).crop((0,0,200,720)).convert('RGB')\nb=Image.open(sys.argv[2]).crop((0,0,200,720)).convert('RGB')\nprint(sum(ImageStat.Stat(ImageChops.difference(a,b)).mean)/3)", first, second], { encoding: "utf8" }));
    check("El fondo avanza entre capturas", movement > 0.5, `diferencia media ${movement.toFixed(2)}`);
    const decoder = childrenOf(app.pid).find((child) => child.comm === "ffmpeg");
    const cpuTicks = () => {
      const fields = fs.readFileSync(`/proc/${decoder.pid}/stat`, "utf8").split(") ")[1].split(" ");
      return Number(fields[11]) + Number(fields[12]);
    };
    const sameDecoder = () => childrenOf(app.pid).some((child) => child.pid === decoder.pid);
    const hide = () => app.run(`await __mv.invoke("plugin:window|close", { label: "main" }); return true;`);
    const show = async () => {
      // La segunda instancia también abre la ventana y reactiva la vista previa;
      // funciona sin un StatusNotifierWatcher en una sesión D-Bus aislada.
      const opener = spawn(binary, [], { env: { ...process.env, XDG_DATA_HOME: app.dirs.data, XDG_CONFIG_HOME: app.dirs.config, XDG_CACHE_HOME: app.dirs.cache }, stdio: "ignore" });
      await new Promise((resolve) => opener.once("exit", resolve));
    };
    await hide(); await sleep(2500);
    let ticks = cpuTicks(); await sleep(1500);
    check("Sin consumidor ni vista previa el decodificador queda en pausa", sameDecoder() && cpuTicks() - ticks <= 1, `${cpuTicks() - ticks} ticks de CPU / 1,5 s`);
    await show(); await sleep(1000);
    ticks = cpuTicks(); await sleep(1500);
    check("Abrir vista previa reanuda el mismo decodificador", sameDecoder() && cpuTicks() > ticks, `${cpuTicks() - ticks} ticks de CPU / 1,5 s`);
    await hide(); await sleep(2000);
    let consumer;
    try {
      consumer = spawn("ffmpeg", ["-v", "error", "-f", "v4l2", "-i", output, "-f", "null", "-"], { stdio: "ignore" });
      const connected = await app.run(`return await __mv.until(async () => (await __mv.invoke("get_engine_status")).consumerConnected, 5000);`);
      ticks = cpuTicks(); await sleep(1500);
      check("Consumidor reanuda el video con ventana oculta", connected && sameDecoder() && cpuTicks() > ticks, `${cpuTicks() - ticks} ticks de CPU / 1,5 s`);
    } finally {
      consumer?.kill("SIGTERM");
      if (consumer && consumer.exitCode === null) await new Promise((resolve) => consumer.once("exit", resolve));
    }
    const disconnected = await app.run(`return await __mv.until(async () => !(await __mv.invoke("get_engine_status")).consumerConnected, 5000);`);
    await sleep(1000); ticks = cpuTicks(); await sleep(1500);
    check("Cerrar consumidor vuelve a pausar sin reiniciar", disconnected && sameDecoder() && cpuTicks() - ticks <= 1, `${cpuTicks() - ticks} ticks de CPU / 1,5 s`);
    await show();
    await app.run("await __mv.invoke('stop_engine'); return true;");
    check("Detener recoge el decodificador", !childrenOf(app.pid).some((child) => child.comm === "ffmpeg"));
  } finally {
    await app.close();
    if (process.env.MASKI_NATIVE_KEEP_FRAMES !== "1") for (const frame of frames) fs.rmSync(frame, { force: true });
    check("Controles restaurados", JSON.stringify(cameraControls()) === JSON.stringify(before), controlsText(cameraControls()));
    check("Nodos libres después del video", nodesFree());
  }
}

const scenarios = { video: videoScenario, engine: engineScenario, cycles: cyclesScenario, tray: trayScenario, autostart: autostartScenario, errors: errorsScenario, diagnostics: diagnosticsScenario, download: downloadScenario, library: libraryScenario, csp: cspScenario, hmr: hmrScenario, browsers: browsersScenario };
const selected = process.argv.slice(2);
if (!selected.length || selected.some((name) => !scenarios[name])) {
  console.error(`Escenarios: ${Object.keys(scenarios).join(", ")}`);
  process.exit(2);
}
log(`Binario ${binary} · datos aislados en ${work} · webcam ${camera} · salida ${output}`);
for (const name of selected) {
  log(`=== ${name} ===`);
  try { await scenarios[name](); } catch (error) { check(`${name} terminó sin excepción`, false, error.stack ?? String(error)); }
}
const failed = results.filter((result) => !result.ok);
log(`Resultado: ${results.length - failed.length}/${results.length} comprobaciones pasan`);
process.exit(failed.length ? 1 : 0);
