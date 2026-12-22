import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

/** Simula sólo IPC y eventos: las acciones ejercitan los hooks y la interfaz reales. */
const lifeCam = [{ id: "camera-0", path: "/dev/video0", name: "LifeCam HD-3000", isVirtual: false }];

/** Entrega un JPEG de ese color a la vista previa cuando lo pide. */
async function sendPreview(page, color) {
  await page.waitForFunction(() => window.__MASKI_TEST__.previewWaiting);
  await page.evaluate(async (color) => {
    const canvas = Object.assign(document.createElement("canvas"), { width: 640, height: 480 });
    const context = canvas.getContext("2d");
    context.fillStyle = color;
    context.fillRect(0, 0, 640, 480);
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg"));
    window.__MASKI_TEST__.pushPreview(await blob.arrayBuffer());
  }, color);
}

/** Color dominante que se ve en la vista previa, o null sin imagen. */
function previewColor(page) {
  return page.locator(".effect-preview").evaluate((image) => {
    if (!image.getAttribute("src") || !image.naturalWidth) return null;
    const context = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d");
    context.drawImage(image, 0, 0, 1, 1);
    const [red, , blue] = context.getImageData(0, 0, 1, 1).data;
    return red > blue ? "red" : "blue";
  });
}

async function mockTauri(page, { modelAvailable = true, withProfile = true, devices = lifeCam, profile: profileOverrides = {}, profiles: extraProfiles = [], system: systemOverrides = {}, setupDone = true } = {}) {
  // La guía de primer uso tapa la ventana: sólo la ven sus pruebas.
  if (setupDone) await page.addInitScript(() => localStorage.setItem("maski-setup-done", "1"));
  await page.route("http://asset.localhost/**", (route) => route.fulfill({ contentType: "image/svg+xml", headers: { "Access-Control-Allow-Origin": "http://127.0.0.1:1432" }, body: '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><rect width="320" height="180" fill="#7451aa"/></svg>' }));
  await page.addInitScript(({ modelAvailable, withProfile, devices, profileOverrides, extraProfiles, systemOverrides }) => {
    const callbacks = new Map();
    const listeners = new Map();
    let nextId = 1;
    const frame = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="640" height="480"><rect width="640" height="480" fill="#7451aa"/></svg>');
    const options = { mode: "image", color: "#7654d6", blurStrength: 50, detectionSensitivity: 65, edgeSoftness: 40, temporalSmoothing: 65, brightness: 100, contrast: 100, backgroundId: "bg-0", mirrorCamera: false, mirrorBackground: false, prioritizeFrameRate: false, segmentationQuality: "auto", cameraBrightnessMode: "camera", cameraBrightness: 50 };
    // Perfil de la versión 4, sin fuente ni expresión salvo que `profile` las
    // añada; `profiles` crea otros a partir de él.
    const profile = { ...options, id: "profile-1", name: "Reunión", cameraPath: "/dev/video0", width: 1280, height: 720, fps: 30, modelId: "rvm-fp32", ...profileOverrides };
    let store = withProfile ? { version: 4, profiles: [profile, ...extraProfiles.map((extra) => ({ ...profile, ...extra }))], activeProfileIds: { "/dev/video0": "profile-1" }, lastProfileId: "profile-1" }
      : { version: 4, profiles: [], activeProfileIds: {}, lastProfileId: null };
    const model = { id: "rvm-fp32", name: "RVM FP32", family: "rvm", variant: "mobilenetv3", precision: "fp32", file: "rvm.onnx", sizeBytes: 100, sha256: "test", license: "GPL-3.0", source: "test", downloadUrl: "test", recommendedFor: "CPU y CUDA", available: modelAvailable, active: true, compatible: true, unavailableReason: null };
    const resnet = { ...model, id: "rvm-resnet50", name: "RVM ResNet50", variant: "resnet50", sizeBytes: 107479165, available: false, active: false };
    const longpipe = { ...resnet, id: "longpipe-large", name: "Longpipe Large", family: "longpipe", sizeBytes: 14209298, license: "MIT", fixedInput: [640, 400] };
    const system = { platform: "Linux", v4l2loopbackLoaded: true, virtualCameraDevice: "/dev/video10", virtualCameraExclusiveCaps: true, cudaAvailable: true, modelAvailable, modelPath: "rvm.onnx", activeModelId: "rvm-fp32", ...systemOverrides };
    // Detenido, Rust deja la cámara virtual en reposo con la imagen de espera.
    const resting = "Motor detenido · la cámara virtual muestra la imagen de espera";
    let engine = { state: "idle", source: "camera", standby: false, selectedCamera: null, virtualCamera: "/dev/video10", idleOutput: true, cameraConnected: false, consumerConnected: false, fps: 0, latency: { capture: null, decode: null, preprocess: null, inference: null, postprocess: null, compose: null, convert: null, write: null }, backend: "RVM CUDA", message: resting };
    const libraries = ["background", "standby"];
    // El archivo de autoarranque; `autostart` lo cambia como si lo editara otro programa.
    let autostart = { enabled: false, path: "/home/prueba/.config/autostart/maski.desktop", otherExecutable: null };
    window.__MASKI_TEST__ = { calls: [], system, failNextSave: false, pushPreview(bytes) { window.__MASKI_TEST__.previewWaiting?.(bytes); }, emit(event, payload) { const callback = callbacks.get(listeners.get(event)); callback?.({ event, id: 1, payload }); } };
    // Lo que publica el cliente de veadotube; `veadotube` lo cambia como si avisara Rust.
    let expressions = { connected: false, message: "", groups: [] };
    window.__MASKI_TEST__.veadotube = (payload) => {
      expressions = payload;
      window.__MASKI_TEST__.emit("veadotube-expressions-changed", payload);
    };
    // Como el submenú «Perfil» de la bandeja: Rust guarda la elección sin
    // reescribir el perfil, cambia su fuente (y lo avisa con el estado) y
    // emite `profile-selected`.
    window.__MASKI_TEST__.selectTrayProfile = (id) => {
      const chosen = store.profiles.find((item) => item.id === id);
      store = { ...store, lastProfileId: id, activeProfileIds: { ...store.activeProfileIds, [chosen.cameraPath]: id } };
      const source = chosen.source ?? "camera";
      if (source !== engine.source) {
        window.__MASKI_TEST__.veadotube(source === "veadotube" ? { connected: false, message: "Conectando con veadotube…", groups: [] } : { connected: false, message: "", groups: [] });
      }
      engine = { ...engine, source };
      window.__MASKI_TEST__.emit("engine-status-changed", engine);
      window.__MASKI_TEST__.emit("profile-selected", store);
      return store;
    };
    window.__MASKI_TEST__.autostart = (changes) => { autostart = { ...autostart, ...changes }; };
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener(event) { listeners.delete(event); } };
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) { const id = nextId++; callbacks.set(id, callback); return id; },
      unregisterCallback(id) { callbacks.delete(id); },
      convertFileSrc(path) { return `http://asset.localhost/${encodeURIComponent(path)}`; },
      async invoke(command, args, options) {
        window.__MASKI_TEST__.calls.push({ command, args, options });
        // Retiene los listados de las dos bibliotecas hasta liberarlos juntos.
        if (command === "list_background_images" && window.__MASKI_TEST__.holdLibrary) {
          const held = window.__MASKI_TEST__.heldLibraries ??= [];
          window.__MASKI_TEST__.releaseLibrary = () => held.splice(0).forEach((resolve) => resolve());
          await new Promise((resolve) => held.push(resolve));
        }
        if (window.__MASKI_TEST__.holdEngine === command) {
          window.__MASKI_TEST__.emit("engine-status-changed", { ...engine, state: command === "start_engine" ? "starting" : "stopping" });
          await new Promise((resolve) => { window.__MASKI_TEST__.releaseEngine = resolve; });
        }
        switch (command) {
          case "plugin:event|listen": listeners.set(args.event, args.handler); return nextId++;
          case "plugin:event|unlisten": return;
          case "get_system_status": return { ...system };
          case "get_engine_status": return engine;
          case "get_recent_errors": return [{ timestampMs: 1, message: "FFmpeg: error de captura de prueba" }];
          case "export_diagnostics": return "/tmp/maski-diagnostico-test.json";
          case "download_model": {
            if (window.__MASKI_TEST__.failNextDownload) {
              window.__MASKI_TEST__.failNextDownload = false;
              throw "No se pudo descargar el modelo: conexión cerrada por el servidor";
            }
            window.__MASKI_TEST__.emit("model-download-progress", { modelId: args.modelId, downloadedBytes: 40, totalBytes: 100, stage: "downloading" });
            await new Promise((resolve) => { window.__MASKI_TEST__.releaseDownload = resolve; });
            for (const other of [resnet, longpipe]) if (args.modelId === other.id) {
              other.available = true;
              return other;
            }
            model.available = true;
            system.modelAvailable = true;
            return model;
          }
          case "get_virtual_camera_command": return "sudo ./scripts/load-virtual-camera.sh";
          case "get_autostart": return autostart;
          case "set_autostart": {
            if (window.__MASKI_TEST__.failNextAutostart) {
              window.__MASKI_TEST__.failNextAutostart = false;
              throw `No se pudo borrar ${autostart.path}: Permiso denegado (os error 13)`;
            }
            // Activar escribe el ejecutable en uso.
            autostart = { ...autostart, enabled: args.enabled, otherExecutable: null };
            return autostart;
          }
          case "list_video_devices": return devices;
          case "list_video_formats": return [{ pixelFormat: "MJPG", description: "Motion JPEG", width: 1280, height: 720, frameRates: [30, 15] }, { pixelFormat: "YUYV", description: "YUYV", width: 640, height: 480, frameRates: [30] }];
          // Cada biblioteca tiene sus fondos: 30 habituales y 3 de espera.
          case "list_background_images": {
            if (!libraries.includes(args.library)) throw "La biblioteca de fondos no es válida";
            return args.library === "standby"
              ? Array.from({ length: 3 }, (_, index) => ({ id: `standby-${index}`, name: `Espera ${index}`, kind: "image", videoHeights: [], durationSeconds: null, thumbnailPath: `/library/espera/thumbnails/standby-${index}.png` }))
              : Array.from({ length: 30 }, (_, index) => ({ id: `bg-${index}`, name: `Fondo ${index}`, kind: "image", videoHeights: [], durationSeconds: null, thumbnailPath: `/library/habitual/thumbnails/bg-${index}.png` })).concat(window.__MASKI_TEST__.extraBackgrounds ?? []);
          }
          case "save_background_image": {
            if (!libraries.includes(options?.headers?.["x-maski-library"])) throw "Falta la biblioteca de la importación";
            if (window.__MASKI_TEST__.failNextImport) {
              window.__MASKI_TEST__.failNextImport = false;
              throw "No se pudo decodificar el fondo: imagen corrupta";
            }
            if (!(args instanceof Uint8Array)) throw "La importación requiere bytes binarios";
            return { id: "bg-imported", name: "Fondo año", kind: "image", videoHeights: [], durationSeconds: null, thumbnailPath: "/library/thumbnails/bg-imported.png" };
          }
          case "begin_video_upload": return 42;
          case "cancel_video_upload": return;
          case "append_video_upload": {
            if (!(args instanceof Uint8Array)) throw "La subida requiere bytes binarios";
            if (window.__MASKI_TEST__.holdChunk) {
              window.__MASKI_TEST__.holdChunk = false;
              await new Promise((resolve) => { window.__MASKI_TEST__.releaseChunk = resolve; });
            }
            return;
          }
          case "import_background_video": {
            if (!libraries.includes(args.library)) throw "La biblioteca de fondos no es válida";
            window.__MASKI_TEST__.emit("background-import-progress", { uploadId: args.uploadId, stage: "normalizing", fraction: 0.4 });
            if (window.__MASKI_TEST__.holdImport) await new Promise((resolve) => { window.__MASKI_TEST__.releaseImport = resolve; });
            if (window.__MASKI_TEST__.failVideo) throw "El video dura 62 s; el máximo es 60 s";
            return { id: "bg-video.video", name: "Parque", kind: "video", videoHeights: window.__MASKI_TEST__.videoOnly720 ? [720] : [720, 1080], durationSeconds: 12, thumbnailPath: "/library/thumbnails/bg-video.png", videoVariants: [
              { resolution: "720", width: 1280, height: 720 },
              ...window.__MASKI_TEST__.videoOnly720 ? [] : [{ resolution: "1080", width: 1920, height: 1080 }],
            ] };
          }
          case "rename_background_image": {
            if (args.name === "Repetido") throw "No se pudo guardar el nombre del fondo: disco lleno";
            return args.name;
          }
          case "delete_background_image": if (!libraries.includes(args.library)) throw "La biblioteca de fondos no es válida"; return;
          case "list_models": return [model, { ...model, id: "rvm-fp16", name: "RVM FP16", precision: "fp16", active: false }, resnet, longpipe];
          case "get_preferences": return store;
          // Como Rust: sólo hay frame para quien lo está esperando.
          case "next_preview_frame": return new Promise((resolve) => { window.__MASKI_TEST__.previewWaiting = (bytes) => { window.__MASKI_TEST__.previewWaiting = null; resolve(bytes); }; });
          case "minimize_window": return;
          case "set_mini_window": return;
          case "set_processing_options":
            // Como Rust con un id que no está en su biblioteca.
            if (args.options.standbyBackgroundId && args.options.standbyBackgroundId === window.__MASKI_TEST__.missingStandby) throw "No se pudo abrir el fondo: No existe el archivo o el directorio (os error 2)";
            return;
          case "save_profile": {
            if (window.__MASKI_TEST__.holdNextSave) {
              window.__MASKI_TEST__.holdNextSave = false;
              await new Promise((resolve) => { window.__MASKI_TEST__.releaseSave = resolve; });
            }
            if (window.__MASKI_TEST__.failNextSave) {
              window.__MASKI_TEST__.failNextSave = false;
              throw new Error("No se pudo escribir el perfil de prueba.");
            }
            const saved = { ...args.profile, id: args.profile.id || `profile-${nextId++}` };
            // Como Rust: el guardado no cambia el orden.
            const known = store.profiles.some((item) => item.id === saved.id);
            store = { ...store, profiles: known ? store.profiles.map((item) => item.id === saved.id ? saved : item) : [...store.profiles, saved], lastProfileId: saved.id, activeProfileIds: { [saved.cameraPath]: saved.id } };
            if (args.startup) store.startupProfileId = saved.id;
            else if (args.startup === false && store.startupProfileId === saved.id) store.startupProfileId = null;
            return store;
          }
          case "reorder_profiles": {
            if (window.__MASKI_TEST__.failNextReorder) {
              window.__MASKI_TEST__.failNextReorder = false;
              throw "No se pudieron guardar los perfiles: disco lleno";
            }
            store = { ...store, profiles: args.ids.map((id) => store.profiles.find((item) => item.id === id)) };
            return store;
          }
          case "delete_profile": {
            const profiles = store.profiles.filter((item) => item.id !== args.profileId);
            store = { ...store, profiles, lastProfileId: null, activeProfileIds: { "/dev/video0": profiles[0]?.id } };
            return store;
          }
          case "start_engine": engine = { ...engine, state: "running", idleOutput: false, selectedCamera: args.cameraPath, cameraConnected: true, fps: args.fps, message: "Cámara activa" }; return engine;
          case "stop_engine": engine = { ...engine, state: "idle", idleOutput: true, standby: false, cameraConnected: false, fps: 0, message: resting }; return engine;
          case "set_source": {
            engine = { ...engine, source: args.source, cameraConnected: false,
              message: engine.state === "running" && args.source === "veadotube" ? "veadotube no está abierto · se muestra el fondo de espera" : engine.message };
            // El cliente avisa al arrancar; al soltarlo, Rust publica el estado vacío.
            const next = args.source === "veadotube"
              ? { connected: false, message: "Conectando con veadotube…", groups: [] } : { connected: false, message: "", groups: [] };
            setTimeout(() => window.__MASKI_TEST__.veadotube(next), 0);
            return engine;
          }
          case "apply_profile_source": {
            // Como set_source; el cliente sólo arranca o se suelta si cambia la fuente.
            const changed = args.source !== engine.source;
            engine = { ...engine, source: args.source };
            if (changed) {
              const next = args.source === "veadotube"
                ? { connected: false, message: "Conectando con veadotube…", groups: [] } : { connected: false, message: "", groups: [] };
              setTimeout(() => window.__MASKI_TEST__.veadotube(next), 0);
            }
            return engine;
          }
          case "get_veadotube_expressions": return expressions;
          case "set_veadotube_expression": {
            if (window.__MASKI_TEST__.failNextExpression) {
              window.__MASKI_TEST__.failNextExpression = false;
              throw "veadotube no está conectado";
            }
            // veadotube confirma el cambio con un peek ~100 ms después.
            const confirmed = { ...expressions, groups: expressions.groups.map((group) => group.id === args.group ? { ...group, current: args.expression } : group) };
            setTimeout(() => window.__MASKI_TEST__.veadotube(confirmed), 100);
            return;
          }
          case "set_standby":
            await new Promise((resolve) => setTimeout(resolve, window.__MASKI_TEST__.standbyDelay ?? 0));
            engine = { ...engine, standby: args.enabled, message: args.enabled ? "En espera · cámara virtual activa con el fondo de pausa" : "Cámara reanudada · efectos activos" }; return engine;
          case "select_model": system.activeModelId = args.modelId; return { ...model, id: args.modelId };
          default: throw new Error(`IPC inesperado: ${command}`);
        }
      },
    };
  }, { modelAvailable, withProfile, devices, profileOverrides, extraProfiles, systemOverrides });
}

/** La pestaña del origen se llama «Cámara» o, con veadotube, «Avatar». */
const originTab = /^(Cámara|Avatar)$/;
const originChoice = (page, value) => page.locator(`[data-origin="${value}"]`);
async function openOrigin(page) {
  await page.getByRole("tab", { name: originTab }).click();
}
async function chooseOrigin(page, value) {
  await openOrigin(page);
  await originChoice(page, value).click();
}
async function expectOrigin(page, value) {
  await openOrigin(page);
  await expect(originChoice(page, value)).toHaveAttribute("aria-pressed", "true");
}
const tile = (page, name) => page.locator(".background-item").filter({ has: page.getByText(name, { exact: true }) });
const profileChip = (page, id) => page.locator(`[data-profile="${id}"]`);
const activeProfile = (page) => page.locator('[data-profile][aria-pressed="true"]');
const chooseProfile = (page, id) => profileChip(page, id).click();
const expectProfile = (page, id) => expect(profileChip(page, id)).toHaveAttribute("aria-pressed", "true");

async function assertWindowFits(page) {
  const metrics = await page.evaluate(() => {
    const shell = document.querySelector(".app-shell");
    const footer = document.querySelector(".quick-bar").getBoundingClientRect();
    const start = document.querySelector(".stage-bar .primary-button").getBoundingClientRect();
    return {
      extraScroll: shell.scrollHeight - shell.clientHeight,
      horizontalScroll: shell.scrollWidth - shell.clientWidth,
      documentScroll: document.documentElement.scrollHeight - window.innerHeight,
      footerBottom: footer.bottom,
      buttonBottom: start.bottom,
      buttonLeft: start.left,
      buttonRight: start.right,
      captureLeft: document.querySelector(".stage-bar").getBoundingClientRect().left,
      captureRight: document.querySelector(".stage-bar").getBoundingClientRect().right,
      height: window.innerHeight,
    };
  });
  expect(metrics.extraScroll).toBe(0);
  expect(metrics.horizontalScroll).toBe(0);
  expect(metrics.documentScroll).toBe(0);
  expect(metrics.footerBottom).toBeLessThanOrEqual(metrics.height);
  expect(metrics.buttonBottom).toBeLessThan(metrics.footerBottom);
  expect(metrics.buttonLeft).toBeGreaterThanOrEqual(metrics.captureLeft);
  expect(metrics.buttonRight).toBeLessThanOrEqual(metrics.captureRight);
}

async function assertBackgroundPanelFits(page) {
  const metrics = await page.locator(".background-panel").evaluate((panel) => {
    const bounds = panel.getBoundingClientRect();
    const grid = panel.querySelector(".background-grid").getBoundingClientRect();
    return {
      extraScroll: panel.scrollHeight - panel.clientHeight,
      scrollTop: panel.scrollTop,
      gridHeight: grid.height,
      gridBottom: grid.bottom,
      panelBottom: bounds.bottom,
      controlsVisible: [...panel.querySelectorAll(".group-header, .selected-background")]
        .every((element) => { const rect = element.getBoundingClientRect(); return rect.top >= bounds.top && rect.bottom <= bounds.bottom; }),
    };
  });
  expect(metrics.extraScroll).toBe(0);
  expect(metrics.scrollTop).toBe(0);
  expect(metrics.controlsVisible).toBe(true);
  expect(metrics.gridHeight).toBeGreaterThanOrEqual(50);
  expect(metrics.gridBottom).toBeLessThanOrEqual(metrics.panelBottom);
}

for (const [width, height] of [[1280, 720], [1366, 768], [960, 640]]) {
  test(`la ventana cabe en ${width}×${height} con una biblioteca de 30 fondos`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await mockTauri(page);
    await page.goto("/");
    await expect(page.getByRole("button", { name: "Encender" })).toBeEnabled();
    await expect(page.locator(".background-tile")).toHaveCount(30);
    await assertWindowFits(page);
    await assertBackgroundPanelFits(page);
    await page.getByRole("button", { name: "Encender" }).click();
    await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
    await assertWindowFits(page);
    const library = await page.locator(".background-grid").evaluate((element) => ({
      columns: getComputedStyle(element).gridTemplateColumns.split(" ").length,
      extraScroll: element.scrollHeight - element.clientHeight,
    }));
    expect(library.columns).toBe(3);
    expect(library.extraScroll).toBeGreaterThan(0);
    await page.locator(".background-grid").evaluate((element) => element.scrollTop = element.scrollHeight);
    await page.getByRole("button", { name: "Fondo 29", exact: true }).click();
    await expect(page.getByRole("button", { name: "Fondo 29", exact: true })).toHaveAttribute("aria-pressed", "true");
    await assertBackgroundPanelFits(page);
    await page.getByRole("button", { name: /^Cuando pausas/ }).click();
    await assertBackgroundPanelFits(page);
    await page.getByRole("button", { name: /^En vivo/ }).click();
    for (const name of ["Recorte", "Cámara", "Fondo"]) {
      await page.getByRole("tab", { name, exact: true }).click();
      await expect(page.getByRole("tab", { name, exact: true })).toHaveAttribute("aria-selected", "true");
      await assertWindowFits(page);
    }
  });
}

test("las pestañas se recorren por teclado y funcionan sin Tauri", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/");
  await page.getByRole("tab", { name: "Fondo", exact: true }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "Recorte", exact: true })).toBeFocused();
  await page.keyboard.press("End");
  await expect(page.getByRole("tab", { name: originTab })).toBeFocused();
  await page.keyboard.press("Home");
  await expect(page.getByRole("tab", { name: "Fondo", exact: true })).toBeFocused();
  await expect(page.getByText("Falta la cámara virtual", { exact: true })).toBeVisible();
  await assertWindowFits(page);
  expect(errors).toEqual([]);
});

test("el diálogo de perfil selecciona el nombre, cancela y devuelve el foco", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  const create = page.getByRole("button", { name: "Crear perfil", exact: true });
  await expect(create).toBeEnabled();
  // Espera al autoguardado inicial antes de contar escrituras del diálogo.
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(1);
  const saves = await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length);
  await create.click();
  const dialog = page.getByRole("dialog", { name: "Nuevo perfil" });
  const name = dialog.getByRole("textbox", { name: "Nombre del perfil" });
  await expect(name).toBeFocused();
  expect(await name.evaluate((input) => input.value.slice(input.selectionStart, input.selectionEnd))).toBe("Reunión");
  await page.keyboard.press("Escape");
  await expect(dialog).not.toBeVisible();
  await expect(create).toBeFocused();
  await create.click();
  await dialog.getByRole("button", { name: "Cancelar", exact: true }).click();
  await expect(dialog).not.toBeVisible();
  await expect(create).toBeFocused();
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(saves);
});

test("la configuración activa y desactiva abrir Maski al iniciar sesión", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  const open = page.getByRole("button", { name: "Configuración", exact: true });
  await open.click();
  const dialog = page.getByRole("dialog", { name: "Configuración" });
  const checkbox = dialog.getByRole("checkbox", { name: "Abrir Maski al iniciar sesión, en la bandeja" });
  // Desactivada por defecto, con su ayuda y el archivo donde se guarda.
  await expect(checkbox).toBeEnabled();
  await expect(checkbox).not.toBeChecked();
  await expect(checkbox).toHaveAccessibleDescription(/disponible antes de abrir Chrome, Zen, Discord o Zoom\..*\/home\/prueba\/\.config\/autostart\/maski\.desktop/);
  await checkbox.click();
  await expect(checkbox).toBeChecked();
  await page.keyboard.press("Escape");
  await expect(dialog).not.toBeVisible();
  await expect(open).toBeFocused();
  // Al volver a abrirla se lee del archivo.
  await open.click();
  await expect(checkbox).toBeChecked();
  await checkbox.click();
  await expect(checkbox).not.toBeChecked();
  await dialog.getByRole("button", { name: "Cerrar", exact: true }).click();
  await expect(dialog).not.toBeVisible();
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls.map((call) => call.command));
  expect(calls.filter((command) => command.endsWith("_autostart")).map(String)).toEqual(["get_autostart", "set_autostart", "get_autostart", "set_autostart"]);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_autostart").map((call) => call.args.enabled))).toEqual([true, false]);
  expect(calls).not.toContain("start_engine");
  expect(calls).not.toContain("stop_engine");
});

test("la configuración avisa de otro ejecutable y conserva la casilla si falla", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.evaluate(() => window.__MASKI_TEST__.autostart({ enabled: true, otherExecutable: "/home/prueba/proyectos/maski/target/debug/maski-app" }));
  await page.getByRole("button", { name: "Configuración", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Configuración" });
  const checkbox = dialog.getByRole("checkbox", { name: "Abrir Maski al iniciar sesión, en la bandeja" });
  const note = dialog.getByRole("status");
  await expect(checkbox).toBeChecked();
  await expect(note).toHaveText("Ahora abre otro ejecutable: /home/prueba/proyectos/maski/target/debug/maski-app. Desactívala y vuelve a activarla para usar este.");
  // Un error deja la casilla como está el archivo y permite reintentar.
  await page.evaluate(() => window.__MASKI_TEST__.failNextAutostart = true);
  await checkbox.click();
  await expect(dialog.getByRole("alert")).toHaveText("No se pudo borrar /home/prueba/.config/autostart/maski.desktop: Permiso denegado (os error 13)");
  await expect(checkbox).toBeChecked();
  await expect(checkbox).toBeEnabled();
  await expect(note).toBeVisible();
  await checkbox.click();
  await expect(checkbox).not.toBeChecked();
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(note).toHaveCount(0);
  // Reactivarla escribe el ejecutable en uso: sin aviso.
  await checkbox.click();
  await expect(checkbox).toBeChecked();
  await expect(note).toHaveCount(0);
});

test("el diálogo conserva el error de guardado y permite crear con Enter", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(1);
  await page.getByRole("button", { name: "Crear perfil", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Nuevo perfil" });
  const name = dialog.getByRole("textbox", { name: "Nombre del perfil" });
  await name.fill("Trabajo");
  await page.evaluate(() => window.__MASKI_TEST__.failNextSave = true);
  await name.press("Enter");
  await expect(dialog.getByRole("alert")).toHaveText("No se pudo escribir el perfil de prueba.");
  await expect(name).toHaveValue("Trabajo");
  await expect(dialog.getByRole("button", { name: "Crear perfil", exact: true })).toBeEnabled();
  await name.press("Enter");
  await expect(dialog).not.toBeVisible();
  await expect(activeProfile(page)).toHaveText("Trabajo");
});

test("editar conserva el perfil y sus ajustes, incluso con un autoguardado pendiente", async ({ page }) => {
  await page.clock.install();
  await mockTauri(page);
  await page.goto("/");
  const edit = page.getByRole("button", { name: "Editar perfil", exact: true });
  await expect(edit).toBeEnabled();
  await page.clock.runFor(500);
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(1);
  await page.getByRole("tab", { name: originTab }).click();
  const brightness = page.getByRole("slider", { name: "Brillo" });
  await brightness.press("End");
  await edit.click();
  const dialog = page.getByRole("dialog", { name: "Editar perfil" });
  const name = dialog.getByRole("textbox", { name: "Nombre del perfil" });
  await expect(name).toBeFocused();
  expect(await name.evaluate((input) => input.value.slice(input.selectionStart, input.selectionEnd))).toBe("Reunión");
  await name.fill("  Trabajo  ");
  await page.evaluate(() => window.__MASKI_TEST__.holdNextSave = true);
  await name.press("Enter");
  await expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseSave)).toBe("function");
  await page.clock.runFor(1000);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(2);
  await page.evaluate(() => window.__MASKI_TEST__.releaseSave());
  await expect(dialog).not.toBeVisible();
  await expect(edit).toBeFocused();
  await expectProfile(page, "profile-1");
  await expect(page.locator("[data-profile]")).toHaveCount(1);
  await expect(activeProfile(page)).toHaveText("Trabajo");
  const saved = await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1).args.profile);
  expect(saved).toMatchObject({ id: "profile-1", name: "Trabajo", cameraPath: "/dev/video0", width: 1280, height: 720, fps: 30, modelId: "rvm-fp32", backgroundId: "bg-0", brightness: 150 });
  await brightness.press("ArrowLeft");
  await page.clock.runFor(500);
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile)).toMatchObject({ id: "profile-1", name: "Trabajo", brightness: 145 });
});

test("editar permite cancelar, valida el nombre y conserva los errores para reintentar", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(1);
  const edit = page.getByRole("button", { name: "Editar perfil", exact: true });
  await edit.click();
  const dialog = page.getByRole("dialog", { name: "Editar perfil" });
  const name = dialog.getByRole("textbox", { name: "Nombre del perfil" });
  await name.fill("Sin guardar");
  await dialog.getByRole("button", { name: "Cancelar", exact: true }).click();
  await expect(edit).toBeFocused();
  await expect(activeProfile(page)).toHaveText("Reunión");
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(1);
  await edit.click();
  await page.keyboard.press("Escape");
  await expect(dialog).not.toBeVisible();
  await expect(edit).toBeFocused();
  await edit.click();
  await name.fill("   ");
  await expect(dialog.getByRole("button", { name: "Guardar cambios", exact: true })).toBeDisabled();
  await name.fill("Trabajo");
  await page.evaluate(() => window.__MASKI_TEST__.failNextSave = true);
  await name.press("Enter");
  await expect(dialog.getByRole("alert")).toHaveText("No se pudo escribir el perfil de prueba.");
  await expect(name).toHaveValue("Trabajo");
  await expect(activeProfile(page)).toHaveText("Reunión");
  await expect(dialog.getByRole("button", { name: "Guardar cambios", exact: true })).toBeEnabled();
  await name.press("Enter");
  await expect(dialog).not.toBeVisible();
  await expectProfile(page, "profile-1");
  await expect(activeProfile(page)).toHaveText("Trabajo");
});

test("el espejo de cámara se guarda y cambia en vivo independientemente de composición y fondos", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expectProfile(page, "profile-1");
  const composition = page.getByRole("button", { name: "Voltear", exact: true });
  const background = page.getByRole("button", { name: "Voltear fondo" });
  await expect(composition).toHaveAttribute("aria-pressed", "false");
  await background.click();
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await page.getByRole("button", { name: "Espera 1", exact: true }).click();
  await background.click();
  await page.getByRole("tab", { name: originTab }).click();
  const camera = page.getByRole("switch", { name: "Voltear sólo mi imagen" });
  await expect(camera).toHaveAttribute("aria-checked", "false");
  await camera.click();
  await expect(camera).toHaveAttribute("aria-checked", "true");
  await expect(composition).toHaveAttribute("aria-pressed", "false");
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await composition.click();
  await expect(camera).toHaveAttribute("aria-checked", "true");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_processing_options").at(-1)?.args.options))
    .toMatchObject({ mirrorComposition: true, mirrorCamera: true, mirrorBackground: true, mirrorStandbyBackground: true });
  await camera.click();
  await expect(composition).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile))
    .toMatchObject({ mirrorComposition: true, mirrorCamera: false, mirrorBackground: true, mirrorStandbyBackground: true });
  await page.getByRole("button", { name: "Actualizar todo", exact: true }).click();
  await expect(page.getByRole("button", { name: "Actualizar todo", exact: true })).toBeEnabled();
  await expect(camera).toHaveAttribute("aria-checked", "false");
  await expect(composition).toHaveAttribute("aria-pressed", "true");
  await camera.click();
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.mirrorCamera)).toBe(true);
  await page.getByRole("button", { name: "Actualizar todo", exact: true }).click();
  await expect(page.getByRole("button", { name: "Actualizar todo", exact: true })).toBeEnabled();
  await expect(camera).toHaveAttribute("aria-checked", "true");
  await page.getByRole("tab", { name: "Fondo", exact: true }).click();
  await expect(background).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await expect(background).toHaveAttribute("aria-pressed", "true");
  await assertWindowFits(page);
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "start_engine")).toHaveLength(1);
  expect(calls.filter((call) => call.command === "stop_engine")).toHaveLength(0);
});

test("el origen veadotube cambia en vivo y la pestaña Origen sólo muestra sus opciones", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.getByRole("tab", { name: originTab }).click();
  const fluidity = page.getByRole("switch", { name: "Mantener los FPS con poca luz" });
  await expectOrigin(page, "/dev/video0");
  await expect(fluidity).toBeEnabled();
  await chooseOrigin(page, "veadotube");
  await expectOrigin(page, "veadotube");
  await expect(page.getByRole("status").filter({ hasText: "veadotube no está abierto" })).toBeVisible();
  await expect(fluidity).toHaveCount(0);
  await expect(page.getByRole("combobox", { name: "Luz de la webcam" })).toHaveCount(0);
  await expect(page.getByRole("slider", { name: "Brillo" })).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Voltear sólo el avatar" })).toBeEnabled();
  await expect(page.getByText("Apaga la cámara para cambiarlos.", { exact: true })).toBeVisible();
  await expect(page.locator(".diagnostics > summary")).toContainText("Sin señal");
  await chooseOrigin(page, "/dev/video0");
  await expect(fluidity).toBeEnabled();
  await assertWindowFits(page);
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "set_source").map((call) => call.args)).toEqual([
    { source: "veadotube", cameraPath: "/dev/video0", modelId: "rvm-fp32" },
    { source: "camera", cameraPath: "/dev/video0", modelId: "rvm-fp32" },
  ]);
  // En caliente: ni se detiene ni se vuelve a iniciar el motor.
  expect(calls.filter((call) => call.command === "start_engine")).toHaveLength(1);
  expect(calls.filter((call) => call.command === "stop_engine")).toHaveLength(0);
});

function thumbnail(width, height, fill) {
  return "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><rect width="${width}" height="${height}" fill="${fill}"/></svg>`);
}

/** Como mini 2.2: un nodo `mini`, ids iguales a los nombres y miniaturas que no siempre son de 128×128. */
const miniExpressions = { connected: true, message: "", groups: [{ id: "mini", name: "avatar state", current: "aaAAA!", expressions: [
  { id: "aaAAA!", name: "aaAAA!", thumbnail: thumbnail(128, 129, "#d9a441") },
  { id: "aaAAA! 2", name: "aaAAA! 2", thumbnail: thumbnail(139, 126, "#41a4d9") },
  { id: "sin miniatura", name: "sin miniatura", thumbnail: null },
] }] };

test("con veadotube no aparece la pestaña Recorte ni el aviso del modelo", async ({ page }) => {
  await mockTauri(page, { modelAvailable: false });
  await page.goto("/");
  const tab = (name) => page.getByRole("tab", { name, exact: true });
  const missingModel = page.getByText("Sin modelo cargado. Descarga uno desde Recorte para activar los efectos.", { exact: true });
  await expect(missingModel).toBeVisible();
  // Abierta en Recorte, elegir veadotube abajo pasa a Origen.
  await tab("Recorte").click();
  await chooseOrigin(page, "veadotube");
  await expect(tab("Recorte")).toHaveCount(0);
  await expect(page.getByRole("tab", { name: originTab })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", await page.getByRole("tab", { name: originTab }).getAttribute("id"));
  await expect(page.getByRole("tabpanel").getByRole("heading", { name: "Expresión" })).toBeVisible();
  await expect(missingModel).toHaveCount(0);
  // El teclado recorre sólo las dos que quedan.
  await tab("Fondo").focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: originTab })).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(tab("Fondo")).toBeFocused();
  await page.getByRole("tab", { name: originTab }).click();
  // Con la webcam vuelve, sin cambiar la pestaña abierta.
  await chooseOrigin(page, "/dev/video0");
  await expect(tab("Recorte")).toBeVisible();
  await expect(page.getByRole("tab", { name: originTab })).toHaveAttribute("aria-selected", "true");
  await expect(missingModel).toBeVisible();
  await tab("Recorte").click();
  await expect(page.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", await tab("Recorte").getAttribute("id"));
});

test("las expresiones de veadotube aparecen en la pestaña Origen y se activan con un clic", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await page.getByRole("tab", { name: originTab }).click();
  const grid = page.getByRole("group", { name: "Expresiones de veadotube" });
  await expect(page.getByRole("heading", { name: "Expresión" })).toHaveCount(0);
  // Con el motor detenido: el cliente arranca con la fuente, no con el motor.
  await chooseOrigin(page, "veadotube");
  await expect(page.getByRole("status").filter({ hasText: "Conectando con veadotube…" })).toBeVisible();
  await expect(grid).toHaveCount(0);
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube(payload), miniExpressions);
  await expect(grid.getByRole("button")).toHaveCount(3);
  await expect(page.getByRole("status").filter({ hasText: "Conectando" })).toHaveCount(0);
  const first = grid.getByRole("button", { name: "aaAAA!", exact: true });
  const second = grid.getByRole("button", { name: "aaAAA! 2", exact: true });
  await expect(first).toHaveAttribute("aria-pressed", "true");
  await expect(second).toHaveAttribute("aria-pressed", "false");
  await expect(second.locator("img")).toHaveAttribute("src", miniExpressions.groups[0].expressions[1].thumbnail);
  await expect(grid.getByRole("button", { name: "sin miniatura" }).locator("img")).toHaveCount(0);
  // La seleccionada no se reenvía; la otra, sí, y se marca al confirmarla veadotube.
  await first.click();
  await second.click();
  await expect(second).toHaveAttribute("aria-pressed", "true");
  await expect(first).toHaveAttribute("aria-pressed", "false");
  await page.evaluate(() => { window.__MASKI_TEST__.failNextExpression = true; });
  await first.click();
  await expect(page.getByRole("alert").filter({ hasText: "veadotube no está conectado" })).toBeVisible();
  await expect(second).toHaveAttribute("aria-pressed", "true");
  // Un cambio hecho desde veadotube también llega.
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube({ ...payload, groups: [{ ...payload.groups[0], current: "sin miniatura" }] }), miniExpressions);
  await expect(grid.getByRole("button", { name: "sin miniatura" })).toHaveAttribute("aria-pressed", "true");
  const tiles = await grid.getByRole("button").evaluateAll((buttons) => buttons.map((button) => Math.round(button.getBoundingClientRect().width)));
  expect(new Set(tiles).size).toBe(1);
  await assertWindowFits(page);
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "set_veadotube_expression").map((call) => call.args)).toEqual([
    { group: "mini", expression: "aaAAA! 2" },
    { group: "mini", expression: "aaAAA!" },
  ]);
  expect(calls.filter((call) => call.command === "start_engine")).toHaveLength(0);
  await chooseOrigin(page, "/dev/video0");
  await expect(grid).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Expresión" })).toHaveCount(0);
});

test("las expresiones explican la conexión y agrupan varios nodos de veadotube", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.getByRole("tab", { name: originTab }).click();
  await chooseOrigin(page, "veadotube");
  await expect(page.getByRole("status").filter({ hasText: "Conectando con veadotube…" })).toBeVisible();
  for (const message of [
    "Abre veadotube para elegir aquí su expresión.",
    "veadotube no ofrece su API local: activa su servidor WebSocket en la configuración de veadotube.",
    "veadotube cerró la conexión. Se reintenta cada segundo.",
    "El avatar de veadotube no tiene expresiones.",
  ]) {
    await page.evaluate((message) => window.__MASKI_TEST__.veadotube({ connected: message.startsWith("El avatar"), message, groups: [] }), message);
    await expect(page.getByRole("status").filter({ hasText: message })).toBeVisible();
    await expect(page.getByRole("group", { name: /^Expresiones/ })).toHaveCount(0);
  }
  // veadotube completo: varios nodos stateEvents con nombre propio.
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube({ ...payload, groups: [
    payload.groups[0],
    { id: "ropa", name: "Ropa", current: null, expressions: [{ id: "abrigo", name: "Abrigo", thumbnail: null }] },
    { id: "vacio", name: "Vacío", current: null, expressions: [] },
  ] }), miniExpressions);
  await expect(page.getByRole("group", { name: "Expresiones: avatar state" }).getByRole("button")).toHaveCount(3);
  const clothes = page.getByRole("group", { name: "Expresiones: Ropa" });
  await expect(clothes.getByRole("button", { name: "Abrigo" })).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByRole("group", { name: "Expresiones: Vacío" })).toHaveCount(0);
  await clothes.getByRole("button", { name: "Abrigo" }).click();
  await expect(clothes.getByRole("button", { name: "Abrigo" })).toHaveAttribute("aria-pressed", "true");
  await assertWindowFits(page);
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "set_veadotube_expression").map((call) => call.args)).toEqual([
    { group: "ropa", expression: "abrigo" },
  ]);
});

const savedProfile = (page) => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile);
const appliedSources = (page) => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "apply_profile_source").map((call) => call.args));

test("aplicar un perfil cambia de fuente en caliente y guarda la expresión elegida en Maski", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page, { profiles: [{ id: "profile-avatar", name: "Avatar", source: "veadotube", expression: { group: "mini", expression: "aaAAA! 2" } }] });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  // El perfil de la versión 4 usa la cámara, sin expresión, y así se guarda.
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", source: "camera", expression: null });
  expect(await appliedSources(page)).toEqual([{ source: "camera", cameraPath: "/dev/video0", modelId: "rvm-fp32", expression: null }]);
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.getByRole("tab", { name: originTab }).click();
  await expectOrigin(page, "/dev/video0");
  await chooseProfile(page, "profile-avatar");
  await expectOrigin(page, "veadotube");
  expect((await appliedSources(page)).at(-1)).toEqual({ source: "veadotube", cameraPath: "/dev/video0", modelId: "rvm-fp32", expression: { group: "mini", expression: "aaAAA! 2" } });
  // Rust la pone con la primera lista de estados.
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube({ ...payload, groups: [{ ...payload.groups[0], current: "aaAAA! 2" }] }), miniExpressions);
  const grid = page.getByRole("group", { name: "Expresiones de veadotube" });
  await expect(grid.getByRole("button", { name: "aaAAA! 2", exact: true })).toHaveAttribute("aria-pressed", "true");
  // La elegida en Maski se autoguarda; un cambio hecho desde veadotube, no.
  await grid.getByRole("button", { name: "aaAAA!", exact: true }).click();
  await expect(grid.getByRole("button", { name: "aaAAA!", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-avatar", source: "veadotube", expression: { group: "mini", expression: "aaAAA!" } });
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube({ ...payload, groups: [{ ...payload.groups[0], current: "sin miniatura" }] }), miniExpressions);
  await expect(grid.getByRole("button", { name: "sin miniatura" })).toHaveAttribute("aria-pressed", "true");
  const saves = await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length);
  await page.waitForTimeout(700);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(saves);
  // Volver a «Reunión» vuelve a la cámara sin expresión; «Avatar» conserva la suya.
  await chooseProfile(page, "profile-1");
  await expectOrigin(page, "/dev/video0");
  await expect(grid).toHaveCount(0);
  expect((await appliedSources(page)).at(-1)).toEqual({ source: "camera", cameraPath: "/dev/video0", modelId: "rvm-fp32", expression: null });
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", source: "camera", expression: null });
  await chooseProfile(page, "profile-avatar");
  await expectOrigin(page, "veadotube");
  expect((await appliedSources(page)).at(-1).expression).toEqual({ group: "mini", expression: "aaAAA!" });
  await assertWindowFits(page);
  // En caliente: ni se detiene ni se vuelve a iniciar el motor.
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "start_engine")).toHaveLength(1);
  expect(calls.filter((call) => call.command === "stop_engine")).toHaveLength(0);
  expect(calls.filter((call) => call.command === "set_source")).toHaveLength(0);
});

test("al abrir Maski se aplica la fuente del perfil y el selector y la bandeja la guardan", async ({ page }) => {
  await mockTauri(page, { profile: { source: "veadotube", expression: { group: "mini", expression: "no-existe" } } });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await page.getByRole("tab", { name: originTab }).click();
  await expectOrigin(page, "veadotube");
  expect(await appliedSources(page)).toEqual([{ source: "veadotube", cameraPath: "/dev/video0", modelId: "rvm-fp32", expression: { group: "mini", expression: "no-existe" } }]);
  // La expresión no está en este avatar: se avisa junto a las que hay y el
  // perfil la conserva.
  const missing = "La expresión «no-existe» del perfil no está en este avatar de veadotube.";
  await page.evaluate(({ payload, message }) => window.__MASKI_TEST__.veadotube({ ...payload, message }), { payload: miniExpressions, message: missing });
  await expect(page.getByRole("status").filter({ hasText: missing })).toBeVisible();
  await expect(page.getByRole("group", { name: "Expresiones de veadotube" }).getByRole("button")).toHaveCount(3);
  await expect.poll(() => savedProfile(page)).toMatchObject({ source: "veadotube", expression: { group: "mini", expression: "no-existe" } });
  // «Actualizar todo» no vuelve a aplicar la fuente ni la expresión.
  await page.getByRole("button", { name: "Actualizar todo" }).click();
  await expect(page.getByRole("button", { name: "Actualizar todo" })).toBeEnabled();
  expect(await appliedSources(page)).toHaveLength(1);
  // El selector guarda la fuente en el perfil, sin tocar su expresión.
  await chooseOrigin(page, "/dev/video0");
  await expect.poll(() => savedProfile(page)).toMatchObject({ source: "camera", expression: { group: "mini", expression: "no-existe" } });
  // La bandeja cambia la fuente en Rust y la ventana la guarda al recibir el estado.
  await page.evaluate(() => window.__MASKI_TEST__.emit("engine-status-changed", {
    state: "idle", source: "veadotube", standby: false, selectedCamera: null, virtualCamera: "/dev/video10", cameraConnected: false, consumerConnected: false, fps: 0,
    latency: { capture: null, decode: null, preprocess: null, inference: null, postprocess: null, compose: null, convert: null, write: null }, backend: "RVM CUDA", message: "Motor detenido",
  }));
  await expectOrigin(page, "veadotube");
  await expect.poll(() => savedProfile(page)).toMatchObject({ source: "veadotube" });
  // Iniciar no vuelve a aplicar el perfil: la fuente ya está en Rust.
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  expect(await appliedSources(page)).toHaveLength(1);
});

test("la ventana sigue al perfil elegido en la bandeja sin volver a aplicar su origen", async ({ page }) => {
  const zoom = { id: "profile-zoom", name: "Zoom", source: "veadotube", expression: { group: "mini", expression: "aaAAA! 2" }, mode: "color", color: "#20c040", fps: 15 };
  await mockTauri(page, { profiles: [zoom] });
  await page.goto("/");
  const fps = page.getByRole("combobox", { name: "FPS" });
  await expectProfile(page, "profile-1");
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1" });
  // Detenido: la ventana aplica ajustes, fondos y formato del perfil y su selector lo marca.
  await page.evaluate(() => window.__MASKI_TEST__.selectTrayProfile("profile-zoom"));
  await expectProfile(page, "profile-zoom");
  await expectOrigin(page, "veadotube");
  await expect(fps).toHaveValue("15");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_processing_options").at(-1)?.args.options))
    .toMatchObject({ mode: "color", color: "#20c040", source: "veadotube", expression: zoom.expression });
  // El autoguardado deja el perfil como estaba, con su fuente y su expresión.
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-zoom", mode: "color", color: "#20c040", fps: 15, source: "veadotube", expression: zoom.expression });
  // Rust ya cambió la fuente y puso la expresión: la ventana no vuelve a hacerlo ni arranca nada.
  expect(await appliedSources(page)).toHaveLength(1);
  let calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => ["set_source", "start_engine", "stop_engine"].includes(call.command))).toHaveLength(0);

  // En marcha cambia en caliente; el formato cuenta al siguiente Iniciar.
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.evaluate(() => window.__MASKI_TEST__.selectTrayProfile("profile-1"));
  await expectProfile(page, "profile-1");
  await expectOrigin(page, "/dev/video0");
  await expect(fps).toHaveValue("30");
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "start_engine").map((call) => call.args.fps)).toEqual([15]);
  expect(calls.filter((call) => ["set_source", "stop_engine"].includes(call.command))).toHaveLength(0);
  expect(await appliedSources(page)).toHaveLength(1);

  // Un autoguardado que termina después de elegir en la bandeja no vuelve a
  // marcar el perfil anterior ni le pone los ajustes del nuevo.
  await page.evaluate(() => { window.__MASKI_TEST__.holdNextSave = true; });
  await page.getByRole("button", { name: "Voltear", exact: true }).click();
  await expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseSave)).toBe("function");
  await page.evaluate(() => window.__MASKI_TEST__.selectTrayProfile("profile-zoom"));
  await expectProfile(page, "profile-zoom");
  await page.evaluate(() => window.__MASKI_TEST__.releaseSave());
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-zoom", mode: "color", mirrorComposition: false });
  await page.waitForTimeout(600);
  await expectProfile(page, "profile-zoom");
  const saves = (await page.evaluate(() => window.__MASKI_TEST__.calls)).filter((call) => call.command === "save_profile").map((call) => call.args.profile);
  expect(saves.filter((saved) => saved.id === "profile-1").every((saved) => saved.mode === "image")).toBe(true);
});

test("sin webcam se puede iniciar con la fuente veadotube, sin perfil que guardar", async ({ page }) => {
  await mockTauri(page, { withProfile: false, devices: [] });
  await page.goto("/");
  const start = page.getByRole("button", { name: "Encender" });
  await openOrigin(page);
  await expect(page.getByRole("group", { name: "Origen" })).toContainText("Sin webcam");
  await expect(start).toBeDisabled();
  await chooseOrigin(page, "veadotube");
  await expect(start).toBeEnabled();
  await start.click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.getByRole("button", { name: "Apagar" }).click();
  await expect(start).toBeEnabled();
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "start_engine").map((call) => call.args)).toEqual([
    { cameraPath: "", width: 1280, height: 720, fps: 30, modelId: "rvm-fp32" },
  ]);
  expect(calls.filter((call) => call.command === "save_profile")).toHaveLength(0);
});

test("elegir una webcam en Origen la usa aunque su perfil guarde veadotube; en marcha no se cambia de webcam", async ({ page }) => {
  await mockTauri(page, {
    devices: [...lifeCam, { id: "camera-2", path: "/dev/video2", name: "Otra webcam", isVirtual: false }],
    profiles: [{ id: "profile-2", name: "Avatar 2", cameraPath: "/dev/video2", source: "veadotube" }],
  });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await chooseOrigin(page, "/dev/video2");
  await expectProfile(page, "profile-2");
  await expectOrigin(page, "/dev/video2");
  expect((await appliedSources(page)).at(-1)).toMatchObject({ source: "camera", cameraPath: "/dev/video2" });
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-2", source: "camera" });
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await expect(originChoice(page, "/dev/video0")).toBeDisabled();
  await expect(originChoice(page, "veadotube")).toBeEnabled();
});

test("los efectos, el perfil y el arranque comparten las mismas opciones", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await page.getByRole("tab", { name: originTab }).click();
  const brightness = page.getByRole("slider", { name: "Brillo" });
  await brightness.press("End");
  for (let index = 0; index < 6; index++) await brightness.press("ArrowLeft");
  await expect(page.getByRole("switch", { name: "Mantener los FPS con poca luz" })).toContainText("puede bajar los FPS");
  await page.getByRole("switch", { name: "Mantener los FPS con poca luz" }).click();
  await expect(page.getByRole("switch", { name: "Mantener los FPS con poca luz" })).toContainText("algo más de ruido");
  await page.getByRole("switch", { name: "Voltear sólo mi imagen" }).click();
  const webcamBrightness = page.getByRole("combobox", { name: "Luz de la webcam" });
  await expect(webcamBrightness).toHaveValue("camera");
  await expect(page.getByRole("slider", { name: "Nivel de luz de la webcam" })).toHaveCount(0);
  await webcamBrightness.selectOption("manual");
  const webcamLevel = page.getByRole("slider", { name: "Nivel de luz de la webcam" });
  await expect(webcamLevel).toHaveValue("50");
  for (let index = 0; index < 4; index++) await webcamLevel.press("ArrowRight");
  await expect.poll(async () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.cameraBrightness)).toBe(70);
  await webcamBrightness.selectOption("auto");
  await expect(page.getByRole("slider", { name: "Nivel de luz de la webcam" })).toHaveCount(0);
  await expect(page.getByText("Mide el brillo de la persona", { exact: false })).toBeVisible();
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  const quality = page.getByRole("combobox", { name: "Calidad del recorte" });
  await page.getByRole("button", { name: "Ajuste fino" }).click();
  await expect(quality).toHaveValue("auto");
  await quality.selectOption("detail");
  await expect(page.getByText("Refina los bordes.", { exact: false })).toBeVisible();
  await expect.poll(async () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.segmentationQuality)).toBe("detail");
  await expect.poll(async () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.brightness)).toBe(120);
  const callsBefore = await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length);
  await page.waitForTimeout(1200);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length)).toBe(callsBefore);
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  const payloads = await page.evaluate(() => {
    const calls = window.__MASKI_TEST__.calls;
    return { options: calls.filter((call) => call.command === "set_processing_options").at(-1).args.options,
      profile: calls.filter((call) => call.command === "save_profile").at(-1).args.profile,
      start: calls.find((call) => call.command === "start_engine").args };
  });
  expect(payloads.options).toMatchObject({ brightness: 120, prioritizeFrameRate: true, mirrorComposition: false, mirrorCamera: true, backgroundId: "bg-0", segmentationQuality: "detail", cameraBrightnessMode: "auto", cameraBrightness: 70 });
  for (const [key, value] of Object.entries(payloads.options)) expect(payloads.profile[key]).toEqual(value);
  expect(payloads.start).toEqual({ cameraPath: "/dev/video0", width: 1280, height: 720, fps: 30, modelId: "rvm-fp32" });
  await page.getByRole("tab", { name: originTab }).click();
  await expect(page.getByRole("combobox", { name: "Resolución" })).toBeDisabled();
  await sendPreview(page, "red");
  await expect(page.getByAltText("Vista previa procesada")).toHaveAttribute("src", /^blob:/);
  expect(await page.getByAltText("Vista previa procesada").evaluate((image) => getComputedStyle(image).objectFit)).toBe("contain");
  await page.getByRole("button", { name: "Apagar" }).click();
  await expect(page.getByRole("button", { name: "Encender" })).toBeEnabled();
  await expect(page.getByAltText("Vista previa procesada")).not.toHaveAttribute("src");
});


test("inicio y detención pendientes conservan navegación y bloquean solicitudes duplicadas", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Encender" })).toBeEnabled();
  for (const command of ["start_engine", "stop_engine"]) {
    await page.evaluate((command) => { window.__MASKI_TEST__.holdEngine = command; }, command);
    await page.getByRole("button", { name: command === "start_engine" ? "Encender" : "Apagar" }).click();
    await expect(page.getByRole("button", { name: "Espera…" })).toBeDisabled();
    await page.getByRole("tab", { name: "Recorte", exact: true }).click();
    await expect(page.getByRole("combobox", { name: "Modelo" })).toBeDisabled();
    await page.getByRole("tab", { name: originTab }).click();
    await expect(page.getByRole("tab", { name: originTab })).toHaveAttribute("aria-selected", "true");
    await page.evaluate(() => { window.__MASKI_TEST__.holdEngine = null; window.__MASKI_TEST__.releaseEngine(); });
    await expect(page.getByRole("button", { name: command === "start_engine" ? "Apagar" : "Encender" })).toBeEnabled();
  }
  const operations = await page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => ["start_engine", "stop_engine"].includes(command)).map(({ command }) => command));
  expect(operations).toEqual(["start_engine", "stop_engine"]);
});


test("los avisos de dispositivos actualizan cámaras sin sondeo periódico", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expectOrigin(page, "/dev/video0");
  await page.evaluate(() => window.__MASKI_TEST__.emit("video-devices-changed", []));
  await expect(page.getByRole("group", { name: "Origen" })).toContainText("Sin webcam");
  await page.evaluate(() => window.__MASKI_TEST__.emit("video-devices-changed", [{ id: "video2", path: "/dev/video2", name: "Reconectada", isVirtual: false }]));
  await expectOrigin(page, "/dev/video2");
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "list_video_devices").length)).toBe(1);
});

test("muestra el último error y permite exportar diagnóstico", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.locator(".diagnostics > summary").click();
  await expect(page.getByText("FFmpeg: error de captura de prueba", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Exportar diagnóstico" }).click();
  await expect(page.getByText("Guardado en /tmp/maski-diagnostico-test.json", { exact: true })).toBeVisible();
});

test("explica cuándo falta exclusive_caps o la cámara virtual de Maski", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect(page.locator(".diagnostics > summary")).toContainText("Todo listo");
  await page.locator(".diagnostics > summary").click();
  await expect(page.getByText("Preparar cámara virtual", { exact: true })).not.toBeVisible();

  await mockTauri(page, { system: { virtualCameraExclusiveCaps: false } });
  await page.reload();
  await expect(page.locator(".diagnostics > summary")).toContainText("Chrome no verá la cámara");
  await page.locator(".diagnostics > summary").click();
  await expect(page.getByText("Activar exclusive_caps", { exact: true })).toBeVisible();
  await expect(page.getByText(/\/dev\/video10 no usa exclusive_caps=1: Chrome, Meet y Discord no la mostrarán/)).toBeVisible();

  await mockTauri(page, { system: { virtualCameraDevice: null, virtualCameraExclusiveCaps: null } });
  await page.reload();
  await expect(page.locator(".diagnostics > summary")).toContainText("Falta la cámara virtual");
  await page.locator(".diagnostics > summary").click();
  await expect(page.getByText(/v4l2loopback está cargado sin «Maski Virtual Camera»/)).toBeVisible();
});

test("la descarga muestra progreso de bytes y conserva la navegación", async ({ page }) => {
  await mockTauri(page, { modelAvailable: false });
  await page.goto("/");
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  page.on("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: /Descargar RVM FP32/ }).click();
  const progress = page.getByRole("progressbar", { name: "Progreso de descarga del modelo" });
  await expect(progress).toHaveAttribute("value", "40");
  await expect(progress).toHaveAttribute("max", "100");
  await page.getByRole("tab", { name: originTab }).click();
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  await page.evaluate(() => window.__MASKI_TEST__.emit("model-download-progress", { modelId: "rvm-fp32", downloadedBytes: 100, totalBytes: 100, stage: "verifying" }));
  await expect(page.getByText("Verificando SHA-256…", { exact: true })).toBeVisible();
  await page.evaluate(() => window.__MASKI_TEST__.releaseDownload());
  await expect(progress).not.toBeVisible();
});


test("elegir un modelo sin descargar acepta su licencia y lo descarga", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  const select = page.getByRole("combobox", { name: "Modelo" });
  await expect(select.locator('option[value="rvm-resnet50"]')).toHaveText("RVM ResNet50 · descargar 102.5 MB");
  page.once("dialog", (dialog) => void dialog.dismiss());
  await select.selectOption("rvm-resnet50");
  await expect(select).toHaveValue("rvm-fp32");
  let license = "";
  page.once("dialog", (dialog) => { license = dialog.message(); void dialog.accept(); });
  await select.selectOption("rvm-resnet50");
  await expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseDownload)).toBe("function");
  await page.evaluate(() => window.__MASKI_TEST__.releaseDownload());
  await expect(select).toHaveValue("rvm-resnet50");
  expect(license).toContain("GPL-3.0");
  const downloads = await page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "download_model").map(({ args }) => args.modelId));
  expect(downloads).toEqual(["rvm-resnet50"]);
});

test("la descarga fallida muestra el detalle del error de Rust", async ({ page }) => {
  await mockTauri(page, { modelAvailable: false });
  await page.goto("/");
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  page.on("dialog", (dialog) => dialog.accept());
  await page.evaluate(() => { window.__MASKI_TEST__.failNextDownload = true; });
  await page.getByRole("button", { name: /Descargar RVM FP32/ }).click();
  await expect(page.getByRole("alert")).toHaveText("No se pudo descargar el modelo: conexión cerrada por el servidor");
  await expect(page.getByRole("button", { name: /Descargar RVM FP32/ })).toBeEnabled();
});

test("la biblioteca carga sin retrasar cámaras, modelos ni perfiles", async ({ page }) => {
  await mockTauri(page);
  await page.addInitScript(() => { window.__MASKI_TEST__.holdLibrary = true; });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Encender" })).toBeEnabled();
  await expectOrigin(page, "/dev/video0");
  await page.getByRole("tab", { name: "Fondo", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "Cargando biblioteca y preparando miniaturas…" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Actualizar todo" })).toBeDisabled();
  await page.evaluate(() => window.__MASKI_TEST__.releaseLibrary());
  await expect(page.locator(".background-tile")).toHaveCount(30);
  await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
});

test("sin perfil elige el primer fondo cuando termina la biblioteca", async ({ page }) => {
  await mockTauri(page, { withProfile: false });
  await page.addInitScript(() => { window.__MASKI_TEST__.holdLibrary = true; });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Encender" })).toBeEnabled();
  await page.evaluate(() => window.__MASKI_TEST__.releaseLibrary());
  await expect(page.getByRole("button", { name: "Actualizar todo" })).toBeEnabled();
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  const options = await page.evaluate(() => window.__MASKI_TEST__.calls.findLast(({ command }) => command === "set_processing_options").args.options);
  expect(options.backgroundId).toBe("bg-0");
});

test("importa bytes binarios y usa la miniatura servida como asset", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect(page.locator(".background-tile")).toHaveCount(30);
  const file = { name: "Fondo año.png", mimeType: "image/png", buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jB1sAAAAASUVORK5CYII=", "base64") };
  const thumbnailRequest = page.waitForRequest((request) => request.url().includes("bg-imported.png"));
  await page.locator('input[type="file"]').setInputFiles(file);
  const imported = page.getByRole("button", { name: "Fondo año", exact: true });
  await expect(imported).toHaveAttribute("aria-pressed", "true");
  await expect(imported.locator("img")).toHaveAttribute("src", /http:\/\/asset\.localhost\//);
  // La respuesta permite el origen de la app, como el protocolo de Tauri.
  expect((await thumbnailRequest).headers().origin).toBe("http://127.0.0.1:1432");
  await expect.poll(() => imported.locator("img").evaluate((image) => image.naturalWidth)).toBe(320);
  const request = await page.evaluate(() => {
    const call = window.__MASKI_TEST__.calls.find(({ command }) => command === "save_background_image");
    return { binary: call.args instanceof Uint8Array, bytes: call.args.length, name: call.options.headers["x-maski-file-name"] };
  });
  expect(request).toEqual({ binary: true, bytes: file.buffer.length, name: encodeURIComponent(file.name) });
  page.on("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "Eliminar Fondo año", exact: true }).click();
  await expect(imported).not.toBeVisible();
  await page.evaluate(() => window.__MASKI_TEST__.failNextImport = true);
  await page.locator('input[type="file"]').setInputFiles(file);
  await expect(page.getByRole("alert")).toHaveText("No se pudo decodificar el fondo: imagen corrupta");
});

test("la CSP de producción permite app, assets y vista previa y bloquea imágenes remotas", async ({ page }) => {
  const csp = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8")).app.security.csp;
  await mockTauri(page);
  await page.addInitScript(() => {
    window.__CSP_VIOLATIONS__ = [];
    document.addEventListener("securitypolicyviolation", (event) => window.__CSP_VIOLATIONS__.push({ directive: event.violatedDirective, uri: event.blockedURI }));
  });
  await page.route("http://127.0.0.1:1432/", async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": csp } });
  });
  await page.goto("/");
  await expect(page.locator(".background-tile")).toHaveCount(30);
  await expect.poll(() => page.locator(".background-item img").first().evaluate((image) => image.complete && image.naturalWidth > 0)).toBe(true);
  await page.getByRole("button", { name: "Encender" }).click();
  await sendPreview(page, "red");
  await expect.poll(() => page.locator(".effect-preview").evaluate((image) => image.complete && image.naturalWidth > 0)).toBe(true);
  expect(await page.evaluate(() => window.__CSP_VIOLATIONS__)).toEqual([]);
  await page.evaluate(() => { const image = new Image(); image.src = "https://example.invalid/maski-test.png"; document.body.append(image); });
  await expect.poll(() => page.evaluate(() => window.__CSP_VIOLATIONS__.some(({ uri }) => uri === "https://example.invalid/maski-test.png"))).toBe(true);
});


test("importar un video usa fragmentos, muestra progreso y guarda la variante por perfil", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeEnabled();
  await page.evaluate(() => { window.__MASKI_TEST__.holdChunk = true; window.__MASKI_TEST__.holdImport = true; });
  await page.locator('input[type="file"]').setInputFiles({ name: "Parque.mp4", mimeType: "video/mp4", buffer: Buffer.alloc(9 * 1024 * 1024, 1) });
  await expect(page.getByRole("button", { name: "Copiando 0 %" })).toBeDisabled();
  // El fragmento se retiene después de pintar el 0 %.
  await expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseChunk)).toBe("function");
  await page.evaluate(() => window.__MASKI_TEST__.releaseChunk());
  await expect(page.getByRole("button", { name: "Normalizando 40 %" })).toBeDisabled();
  await page.evaluate(() => window.__MASKI_TEST__.emit("background-import-progress", { uploadId: 99, stage: "normalizing", fraction: 0.9 }));
  await expect(page.getByRole("button", { name: "Normalizando 40 %" })).toBeDisabled();
  const chunks = await page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "append_video_upload")
    .map(({ args, options }) => ({ binary: args instanceof Uint8Array, length: args.length, headers: options.headers })));
  expect(chunks).toEqual([
    { binary: true, length: 8 * 1024 * 1024, headers: { "x-maski-upload-id": "42", "x-maski-offset": "0" } },
    { binary: true, length: 1024 * 1024, headers: { "x-maski-upload-id": "42", "x-maski-offset": String(8 * 1024 * 1024) } },
  ]);
  await page.evaluate(() => window.__MASKI_TEST__.releaseImport());
  await expect(page.getByLabel("Video, 12 segundos", { exact: true })).toHaveText("0:12");
  const resolution = page.getByRole("combobox", { name: "Calidad del video" });
  await expect(resolution).toHaveValue("auto");
  await assertWindowFits(page);
  await resolution.selectOption("1080");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "save_profile").at(-1)?.args.profile.videoResolution)).toBe("1080");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "set_processing_options").at(-1)?.args.options.videoResolution)).toBe("1080");
  await resolution.selectOption("720");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "save_profile").at(-1)?.args.profile.videoResolution)).toBe("720");
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command, args }) => command === "plugin:event|unlisten" && args.event === "background-import-progress").length)).toBe(1);
});

test("un video sin variante 1080 la deshabilita y un fallo de importación permite reintentar", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeEnabled();
  const file = { name: "Parque.webm", mimeType: "video/webm", buffer: Buffer.from("video") };
  await page.evaluate(() => window.__MASKI_TEST__.failVideo = true);
  await page.locator('input[type="file"]').setInputFiles(file);
  await expect(page.getByRole("alert")).toHaveText("El video dura 62 s; el máximo es 60 s");
  await expect(page.getByRole("combobox", { name: "Calidad del video" })).toHaveCount(0);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.some(({ command, args }) => command === "cancel_video_upload" && args.uploadId === 42))).toBe(true);
  await page.evaluate(() => { window.__MASKI_TEST__.failVideo = false; window.__MASKI_TEST__.videoOnly720 = true; });
  await page.locator('input[type="file"]').setInputFiles(file);
  const resolution = page.getByRole("combobox", { name: "Calidad del video" });
  await expect(resolution).toBeVisible();
  await expect(resolution.locator('option[value="1080"]')).toHaveAttribute("disabled", "");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

for (const extension of ["gif", "webp"]) {
  test(`Importa ${extension.toUpperCase()} animado como fondo de video`, async ({ page }) => {
    await mockTauri(page);
    await page.goto("/");
    await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeEnabled();
    await page.locator('input[type="file"]').setInputFiles({
      name: `Animación.${extension}`, mimeType: `image/${extension}`,
      buffer: readFileSync(new URL(`./fixtures/variable-delays.${extension}`, import.meta.url)),
    });
    await expect(page.getByRole("combobox", { name: "Calidad del video" })).toBeVisible();
    const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
    expect(calls.some(({ command, args }) => command === "import_background_video" && args.fileName === `Animación.${extension}`)).toBe(true);
    expect(calls.some(({ command }) => command === "save_background_image")).toBe(false);
  });
}

test("WebP estático conserva la importación de imagen", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Importar imagen o video" })).toBeEnabled();
  // Cabecera VP8X válida sin el flag de animación.
  const header = Buffer.alloc(30);
  header.write("RIFF", 0); header.write("WEBPVP8X", 8);
  await page.locator('input[type="file"]').setInputFiles({ name: "Foto.webp", mimeType: "image/webp", buffer: header });
  await expect(page.getByRole("button", { name: "Fondo año", exact: true })).toBeVisible();
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.some(({ command }) => command === "save_background_image")).toBe(true);
  expect(calls.some(({ command }) => command === "begin_video_upload")).toBe(false);
  await expect(page.getByRole("combobox", { name: "Calidad del video" })).toHaveCount(0);
});


test("pausa con un segundo fondo y reanuda sin detener el servicio", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await expect(page.getByRole("button", { name: "Fondo oscuro", exact: true })).toHaveAttribute("aria-pressed", "true");
  const pause = page.getByRole("button", { name: "Pausar", exact: true });
  const resume = page.getByRole("button", { name: "Volver", exact: true });
  const stage = page.locator(".preview-stage");
  const badge = page.locator(".preview-badge");
  // Apagada sólo se puede encender: no hay nada que pausar ni que apagar.
  await expect(pause).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Apagar", exact: true })).toHaveCount(0);
  await expect(badge).toHaveText("Apagada");
  await expect(stage).toHaveClass(/is-off/);
  await page.getByRole("button", { name: "Espera 1", exact: true }).click();
  await expect(page.getByRole("button", { name: "Espera 1", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Encender", exact: true }).click();
  await expect(badge).toHaveText("En vivo");
  await expect(stage).toHaveClass(/is-live/);
  await page.keyboard.press("Tab");
  await pause.focus();
  await expect(pause).toHaveCSS("outline-style", "solid");
  await pause.click();
  await expect(badge).toHaveText("En pausa");
  await expect(stage).toHaveClass(/is-paused/);
  await expect(page.getByText("Estás en pausa", { exact: true })).toBeVisible();
  await expect(resume).toBeEnabled();
  await expect(page.getByRole("button", { name: "Apagar", exact: true })).toBeEnabled();
  await assertWindowFits(page);
  await resume.click();
  await expect(badge).toHaveText("En vivo");
  await expect(pause).toBeEnabled();
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "start_engine")).toHaveLength(1);
  expect(calls.filter((call) => call.command === "stop_engine")).toHaveLength(0);
  expect(calls.filter((call) => call.command === "set_standby").map((call) => call.args.enabled)).toEqual([true, false]);
  expect(calls.filter((call) => call.command === "set_processing_options").at(-1).args.options).toMatchObject({ backgroundId: "bg-0", standbyBackgroundId: "standby-1" });
});

test("importa un video de espera sin cambiar el fondo habitual y sincroniza la pausa del tray", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await page.getByRole("button", { name: "Importar fondo de espera", exact: true }).click();
  await page.locator('input[type="file"]').setInputFiles({ name: "espera.mp4", mimeType: "video/mp4", buffer: Buffer.from("mock video") });
  await expect(tile(page, "Parque")).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByLabel("Calidad del video")).toHaveValue("original");
  await page.getByRole("button", { name: "Fondo oscuro", exact: true }).click();
  await expect(page.getByRole("button", { name: "Fondo oscuro", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(tile(page, "Parque")).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByLabel("Calidad del video")).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.standbyBackgroundId)).toBe(null);
  await tile(page, "Parque").click();
  await expect(page.getByLabel("Calidad del video")).toHaveValue("original");
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  // El video se importó en la biblioteca de espera y no aparece en la habitual.
  await expect(tile(page, "Parque")).toHaveCount(0);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.find(({ command }) => command === "import_background_video").args.library)).toBe("standby");
  await page.getByRole("button", { name: "Encender", exact: true }).click();
  await page.evaluate(() => window.__MASKI_TEST__.emit("engine-status-changed", {
    state: "running", standby: true, selectedCamera: "/dev/video0", virtualCamera: "/dev/video10",
    cameraConnected: true, consumerConnected: true, fps: 30, latency: {}, backend: "RVM CUDA", message: "En espera",
  }));
  await expect(page.getByRole("button", { name: "Volver", exact: true })).toBeEnabled();
  await expect(page.locator(".preview-badge")).toHaveText("En pausa");
  await expect(page.locator(".preview-badge")).toHaveText("En pausa");
  await page.evaluate(() => window.__MASKI_TEST__.emit("engine-status-changed", {
    state: "running", standby: false, selectedCamera: "/dev/video0", virtualCamera: "/dev/video10",
    cameraConnected: true, consumerConnected: true, fps: 30, latency: {}, backend: "RVM CUDA", message: "Cámara reanudada",
  }));
  await expect(page.getByRole("button", { name: "Pausar", exact: true })).toBeEnabled();
  await expect(page.locator(".preview-badge")).toHaveText("En vivo");
  await page.getByRole("button", { name: "Apagar", exact: true }).click();
  await expect(page.getByRole("button", { name: "Pausar", exact: true })).toHaveCount(0);
  await expect(page.locator(".preview-badge")).toHaveText("Apagada");
});

test("cada pestaña de Fondo muestra, importa y borra sólo en su biblioteca", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expect(page.locator(".background-tile")).toHaveCount(30);
  await expect(page.getByRole("button", { name: "Espera 0", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  // «Fondo oscuro» y los tres de espera, sin los habituales.
  await expect(page.locator(".background-tile")).toHaveCount(4);
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveCount(0);
  await assertBackgroundPanelFits(page);
  const file = { name: "Fondo año.png", mimeType: "image/png", buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jB1sAAAAASUVORK5CYII=", "base64") };
  const imported = page.getByRole("button", { name: "Fondo año", exact: true });
  await page.getByRole("button", { name: "Importar fondo de espera", exact: true }).click();
  await page.locator('input[type="file"]').setInputFiles(file);
  await expect(imported).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(imported).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  // El mismo archivo en Habitual es otra copia; el mock devuelve el mismo id.
  await page.getByRole("button", { name: "Importar imagen o video", exact: true }).click();
  await page.locator('input[type="file"]').setInputFiles(file);
  await expect(imported).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".background-tile")).toHaveCount(31);
  page.on("dialog", (dialog) => dialog.accept());
  // Borrarlo en Habitual no lo quita de En espera ni cambia su selección.
  await page.getByRole("button", { name: "Eliminar Fondo año", exact: true }).click();
  await expect(imported).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await expect(imported).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Eliminar Fondo año", exact: true }).click();
  await expect(imported).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Fondo oscuro", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(page.getByRole("button", { name: "Fondo 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter(({ command }) => command === "list_background_images").map(({ args }) => args.library).sort()).toEqual(["background", "standby"]);
  expect(calls.filter(({ command }) => command === "save_background_image").map(({ options }) => options.headers["x-maski-library"])).toEqual(["standby", "background"]);
  expect(calls.filter(({ command }) => command === "delete_background_image").map(({ args }) => args)).toEqual([
    { backgroundId: "bg-imported", library: "background" }, { backgroundId: "bg-imported", library: "standby" },
  ]);
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "set_processing_options").at(-1)?.args.options))
    .toMatchObject({ backgroundId: "bg-0", standbyBackgroundId: null });
});

test("un fondo de espera que no está en su biblioteca se trata como inexistente", async ({ page }) => {
  // Un id de la biblioteca habitual guardado como fondo de espera.
  await mockTauri(page, { profile: { standbyBackgroundId: "bg-3" } });
  await page.addInitScript(() => { window.__MASKI_TEST__.missingStandby = "bg-3"; });
  await page.goto("/");
  await expect(page.getByRole("alert")).toHaveText("No se pudo abrir el fondo: No existe el archivo o el directorio (os error 2)");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  await expect(page.locator(".background-tile")).toHaveCount(4);
  await expect(page.locator('.background-item[aria-pressed="true"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Espera 0", exact: true }).click();
  await expect(page.getByRole("button", { name: "Espera 0", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("la vista previa conserva el frame anterior hasta decodificar el siguiente y descarta cargas ocultas", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  const requests = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "next_preview_frame").length);
  await expect(page.getByRole("button", { name: "Encender", exact: true })).toBeEnabled();
  // Apagada no se pide ningún frame.
  expect(await requests()).toBe(0);
  await page.getByRole("button", { name: "Encender", exact: true }).click();
  const image = page.locator(".effect-preview");
  await sendPreview(page, "red");
  await expect.poll(() => previewColor(page)).toBe("red");
  await page.evaluate(() => {
    const decode = Image.prototype.decode;
    Image.prototype.decode = async function () {
      if (window.__MASKI_TEST__.holdPreview) {
        window.__MASKI_TEST__.holdPreview = false;
        await new Promise((resolve) => { window.__MASKI_TEST__.releasePreview = resolve; });
      }
      return decode.call(this);
    };
    window.__MASKI_TEST__.holdPreview = true;
  });
  await page.getByRole("button", { name: "Pausar", exact: true }).click();
  await sendPreview(page, "blue");
  await page.waitForFunction(() => window.__MASKI_TEST__.releasePreview);
  expect(await previewColor(page)).toBe("red");
  // Mientras decodifica no pide otro: los frames no se acumulan.
  const pending = await requests();
  await page.waitForTimeout(150);
  expect(await requests()).toBe(pending);
  await page.evaluate(() => window.__MASKI_TEST__.releasePreview());
  await expect.poll(() => previewColor(page)).toBe("blue");
  // Un JPEG incompleto conserva la última vista válida y se sigue pidiendo.
  await page.waitForFunction(() => window.__MASKI_TEST__.previewWaiting);
  await page.evaluate(() => window.__MASKI_TEST__.pushPreview(new Uint8Array([0xff, 0xd8, 0]).buffer));
  await page.waitForFunction(() => window.__MASKI_TEST__.previewWaiting);
  expect(await previewColor(page)).toBe("blue");
  // Oculta la ventana mientras se decodifica uno: se descarta y no pide más.
  await page.evaluate(() => { window.__MASKI_TEST__.releasePreview = null; window.__MASKI_TEST__.holdPreview = true; });
  await sendPreview(page, "red");
  await page.waitForFunction(() => window.__MASKI_TEST__.releasePreview);
  const beforeHiding = await requests();
  await page.evaluate(() => window.__MASKI_TEST__.emit("gui-visibility-changed", false));
  await expect(image).not.toHaveAttribute("src");
  await page.evaluate(() => window.__MASKI_TEST__.releasePreview());
  await page.waitForTimeout(150);
  await expect(image).not.toHaveAttribute("src");
  expect(await requests()).toBe(beforeHiding);
  await page.evaluate(() => window.__MASKI_TEST__.emit("gui-visibility-changed", true));
  await sendPreview(page, "blue");
  await expect.poll(() => previewColor(page)).toBe("blue");
});

test("arrastrar un deslizador aplica los ajustes en vivo sin saturar el motor", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("tab", { name: originTab }).click();
  const slider = page.getByRole("slider", { name: "Brillo" });
  await expect(slider).toHaveValue("100");
  await page.waitForTimeout(200);
  const sent = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter(({ command }) => command === "set_processing_options").map(({ args }) => args.options.brightness));
  const before = (await sent()).length;
  // Un cambio cada 20 ms durante 600 ms, sin pausas.
  await slider.evaluate(async (input) => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    for (let value = 101; value <= 130; value++) {
      set.call(input, String(value));
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  });
  const during = (await sent()).slice(before);
  expect(during.length).toBeGreaterThanOrEqual(4);
  expect(during.length).toBeLessThanOrEqual(15);
  await expect.poll(async () => (await sent()).at(-1)).toBe(130);
});

test("minimizar pasa por Rust, que detiene la vista previa", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Minimizar ventana" }).click();
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.some(({ command }) => command === "minimize_window"))).toBe(true);
});


test("los subpaneles conservan calidad y espejo independientes con opciones visibles sin scroll del panel", async ({ page }) => {
  const csp = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8")).app.security.csp;
  await page.route("http://127.0.0.1:1432/", async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": csp } });
  });
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: /^Cuando pausas/ }).click();
  const mirror = page.getByRole("button", { name: "Voltear fondo" });
  // «Fondo oscuro» no se puede voltear.
  await expect(mirror).toHaveCount(0);
  await page.getByRole("button", { name: "Importar fondo de espera", exact: true }).click();
  await page.locator('input[type="file"]').setInputFiles({ name: "espera.mp4", mimeType: "video/mp4", buffer: Buffer.from("mock video") });
  const quality = page.getByLabel("Calidad del video");
  await expect(quality).toHaveValue("original");
  await expect(quality.locator('option[value="original"]')).toHaveText("Máxima · 1920×1080");
  await expect(mirror).toBeEnabled();
  await mirror.click();
  await expect(mirror).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".background-panel video")).toHaveCount(0);
  await assertBackgroundPanelFits(page);
  await quality.selectOption("720");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.standbyVideoResolution)).toBe("720");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.mirrorStandbyBackground)).toBe(true);
  await page.screenshot({ path: "/tmp/maski-background-subtabs.png" });
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(mirror).toHaveAttribute("aria-pressed", "false");
  await mirror.click();
  // El video de espera no está en Habitual: se importa otra copia.
  await expect(tile(page, "Parque")).toHaveCount(0);
  await page.getByRole("button", { name: "Importar imagen o video", exact: true }).click();
  await page.locator('input[type="file"]').setInputFiles({ name: "espera.mp4", mimeType: "video/mp4", buffer: Buffer.from("mock video") });
  await expect(tile(page, "Parque")).toHaveAttribute("aria-pressed", "true");
  await expect(quality).toHaveValue("auto");
  await assertBackgroundPanelFits(page);
  await quality.selectOption("1080");
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.videoResolution)).toBe("1080");
  await page.getByRole("button", { name: /^Cuando pausas/ }).focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: /^Cuando pausas/ })).toHaveAttribute("aria-expanded", "true");
  await expect(quality).toHaveValue("720");
  await expect(mirror).toHaveAttribute("aria-pressed", "true");
  await mirror.click();
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile)).toMatchObject({ mirrorBackground: true, mirrorStandbyBackground: false });
  await assertBackgroundPanelFits(page);
  await page.getByRole("button", { name: /^En vivo/ }).click();
  await expect(quality).toHaveValue("1080");
  await expect(mirror).toHaveAttribute("aria-pressed", "true");
  await assertBackgroundPanelFits(page);
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls);
  expect(calls.filter((call) => call.command === "set_processing_options").at(-1).args.options).toMatchObject({ mirrorBackground: true, mirrorStandbyBackground: false });
  expect(calls.some((call) => call.command === "start_engine" || call.command === "set_standby")).toBe(false);
  await assertWindowFits(page);
});

test("la letra incluida se carga y ningún texto baja de 13 px", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await mockTauri(page);
  await page.goto("/");
  await expect(page.locator(".background-tile")).toHaveCount(30);
  expect(await page.evaluate(async () => (await document.fonts.load('14px "Figtree Variable"')).length)).toBeGreaterThan(0);
  await page.locator(".diagnostics > summary").click();
  for (const name of ["Fondo", "Recorte", "Cámara"]) {
    await page.getByRole("tab", { name, exact: true }).click();
    const smallest = await page.evaluate(() => Math.min(...[...document.querySelectorAll("body *")]
      .filter((element) => element.getClientRects().length && [...element.childNodes].some((node) => node.nodeType === 3 && node.textContent.trim()))
      .map((element) => parseFloat(getComputedStyle(element).fontSize))));
    expect(smallest).toBeGreaterThanOrEqual(13);
  }
});

test("el tema se elige en Configuración y se recuerda", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  const root = page.locator("html");
  await expect(root).toHaveAttribute("data-theme", "dark");
  await page.getByRole("button", { name: "Configuración", exact: true }).click();
  await expect(page.getByRole("radio", { name: "Oscuro" })).toBeChecked();
  await page.getByText("Claro", { exact: true }).click();
  await expect(root).toHaveAttribute("data-theme", "light");
  await expect(page.locator(".app-shell")).toHaveCSS("background-color", "rgb(233, 232, 239)");
  await page.reload();
  await expect(root).toHaveAttribute("data-theme", "light");
});

test("el recorte se ajusta por síntoma y el ajuste fino muestra los valores", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  await expect(page.getByRole("button", { name: /^Se ve bien/ })).toHaveAttribute("aria-pressed", "true");
  const flicker = page.getByRole("button", { name: /^El borde parpadea/ });
  await flicker.click();
  await expect(flicker).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => savedProfile(page)).toMatchObject({ detectionSensitivity: 65, edgeSoftness: 50, temporalSmoothing: 85 });
  await page.getByRole("button", { name: "Ajuste fino" }).click();
  await expect(page.getByRole("slider", { name: "Estabilidad" })).toHaveValue("85");
  // Un valor propio ya no corresponde a ningún síntoma.
  await page.getByRole("slider", { name: "Estabilidad" }).press("ArrowLeft");
  await expect(page.getByRole("group", { name: "Ajuste del contorno" }).locator('[aria-pressed="true"]')).toHaveCount(0);
});

test("un perfil con el antiguo modo Recorte aparece como color negro sin reescribirlo", async ({ page }) => {
  await mockTauri(page, { profile: { mode: "transparent" } });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await expect(page.getByRole("button", { name: "Color", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("button", { name: "Negro", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => savedProfile(page)).toMatchObject({ mode: "transparent" });
  await page.getByRole("button", { name: "Verde", exact: true }).click();
  await expect.poll(() => savedProfile(page)).toMatchObject({ mode: "color", color: "#2f7d6b" });
  await page.getByRole("button", { name: "Fondo 3", exact: true }).click();
  await expect.poll(() => savedProfile(page)).toMatchObject({ mode: "image", backgroundId: "bg-3" });
});

test("un perfil guarda las apps que lo activan y el autoguardado las conserva", async ({ page }) => {
  await mockTauri(page, { profile: { apps: ["zoom", "obs-raro"] } });
  await page.goto("/");
  const lastSaved = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").at(-1)?.args.profile.apps);
  await expect.poll(lastSaved).toEqual(["zoom", "obs-raro"]);
  await page.evaluate(async () => window.__MASKI_TEST__.emit("engine-status-changed", { ...await window.__TAURI_INTERNALS__.invoke("get_engine_status"), state: "running", cameraConnected: true, consumerConnected: true, consumerApp: "Brave" }));
  await expect(page.getByText("Brave te está viendo", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Editar perfil" }).click();
  const dialog = page.getByRole("dialog", { name: "Editar perfil" });
  await expect(dialog.getByRole("checkbox", { name: "Zoom" })).toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: "obs-raro" })).toBeChecked();
  await dialog.getByRole("checkbox", { name: "Zoom" }).uncheck();
  await dialog.getByRole("checkbox", { name: "Brave" }).check();
  await dialog.getByRole("button", { name: "Guardar cambios" }).click();
  await expect(dialog).not.toBeVisible();
  await expect.poll(lastSaved).toEqual(["obs-raro", "brave"]);
  // Un ajuste posterior se guarda sin perder las apps.
  const saves = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").length);
  const before = await saves();
  await page.getByRole("button", { name: "Voltear", exact: true }).first().click();
  await expect.poll(saves).toBeGreaterThan(before);
  expect(await lastSaved()).toEqual(["obs-raro", "brave"]);
});

test("los perfiles se reordenan arrastrándolos y el modo mini sigue ese orden", async ({ page }) => {
  await mockTauri(page, { profiles: [{ id: "profile-largo", name: "Clases con un nombre bastante más largo" }, { id: "profile-zoom", name: "Zoom" }] });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  const nav = page.getByRole("navigation", { name: "Perfiles" });
  const order = () => nav.getByRole("button").evaluateAll((chips) => chips.map((chip) => chip.dataset.profile));
  const sent = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "reorder_profiles").map((call) => call.args.ids));
  const chip = (id) => nav.locator(`[data-profile="${id}"]`);
  const grab = async (id) => {
    await expect(chip(id)).toBeEnabled();
    const box = await chip(id).boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
  };
  const slide = async (id, side) => {
    const box = await chip(id).boundingBox();
    await page.mouse.move(side === "left" ? box.x + 2 : box.x + box.width - 2, box.y + box.height / 2, { steps: 12 });
  };
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1" });
  expect(await order()).toEqual(["profile-1", "profile-largo", "profile-zoom"]);

  // El último pasa a ser el primero; se ve mientras se arrastra y no se elige.
  await grab("profile-zoom");
  await slide("profile-1", "left");
  expect(await order()).toEqual(["profile-zoom", "profile-1", "profile-largo"]);
  expect(await sent()).toEqual([]);
  await page.mouse.up();
  await expect.poll(sent).toEqual([["profile-zoom", "profile-1", "profile-largo"]]);
  await expectProfile(page, "profile-1");
  // El autoguardado conserva el orden, y un clic normal sigue eligiendo.
  await page.getByRole("button", { name: "Voltear", exact: true }).click();
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", mirrorComposition: true });
  await expect(chip("profile-zoom")).toBeEnabled();
  expect(await order()).toEqual(["profile-zoom", "profile-1", "profile-largo"]);
  await chip("profile-zoom").click();
  await expectProfile(page, "profile-zoom");

  // Escape, o soltarlo en su sitio, no guarda nada.
  await grab("profile-zoom");
  await slide("profile-largo", "right");
  expect(await order()).toEqual(["profile-1", "profile-largo", "profile-zoom"]);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  expect(await order()).toEqual(["profile-zoom", "profile-1", "profile-largo"]);
  expect(await sent()).toHaveLength(1);

  // Con el teclado, sin perder el foco.
  await expect(chip("profile-zoom")).toBeEnabled();
  await chip("profile-zoom").focus();
  await page.keyboard.press("Alt+ArrowRight");
  await expect.poll(order).toEqual(["profile-1", "profile-zoom", "profile-largo"]);
  await expect(chip("profile-zoom")).toBeFocused();
  // Si no se pudo guardar, vuelve al orden anterior y lo avisa.
  await page.evaluate(() => { window.__MASKI_TEST__.failNextReorder = true; });
  await page.keyboard.press("Alt+ArrowLeft");
  await expect(page.getByRole("alert").filter({ hasText: "Error al guardar" })).toBeVisible();
  expect(await order()).toEqual(["profile-1", "profile-zoom", "profile-largo"]);

  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "Perfil" }).getByRole("option")).toHaveText(["Reunión", "Zoom", "Clases con un nombre bastante más largo"]);
});

test("guardar los cambios solos no parpadea ni pierde nada al cambiar de perfil", async ({ page }) => {
  await mockTauri(page, { profiles: [{ id: "profile-zoom", name: "Zoom" }] });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1" });
  const saves = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile").map((call) => call.args.profile));
  const bar = page.locator(".profile-bar");
  const flip = page.getByRole("button", { name: "Voltear", exact: true });
  // Cualquier cambio en la barra o el selector mientras se guarda.
  const watch = (selector) => page.evaluate((selector) => {
    const changes = window.__MASKI_TEST__.changes = [];
    new MutationObserver((records) => changes.push(...records.map((record) => `${record.type} ${record.attributeName ?? ""}`)))
      .observe(document.querySelector(selector), { attributes: true, childList: true, characterData: true, subtree: true });
  }, selector);
  const changes = () => page.evaluate(() => window.__MASKI_TEST__.changes);
  const holdSave = () => page.evaluate(() => { window.__MASKI_TEST__.releaseSave = null; window.__MASKI_TEST__.holdNextSave = true; });
  const saving = () => expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseSave)).toBe("function");
  const release = () => page.evaluate(() => window.__MASKI_TEST__.releaseSave());

  await watch(".profile-bar");
  await holdSave();
  await flip.click();
  await saving();
  await expect(bar.getByRole("button", { disabled: true })).toHaveCount(0);
  // Elegir otro mientras se guarda: sigue siendo ese y el primero queda guardado.
  expect(await changes()).toEqual([]);
  await chooseProfile(page, "profile-zoom");
  await release();
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-zoom", mirrorComposition: false });
  await expectProfile(page, "profile-zoom");
  await chooseProfile(page, "profile-1");
  await expect(flip).toHaveAttribute("aria-pressed", "true");

  // Un cambio seguido de otro perfil, antes de que se guarde solo, tampoco se pierde.
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", mirrorComposition: true });
  const before = (await saves()).length;
  await page.evaluate(() => {
    [...document.querySelectorAll(".quick-button")].find((button) => button.textContent === "Voltear").click();
  });
  await expect(flip).toHaveAttribute("aria-pressed", "false");
  await chooseProfile(page, "profile-zoom");
  await expect.poll(async () => (await saves()).slice(before).map(({ id, mirrorComposition }) => [id, mirrorComposition]))
    .toEqual([["profile-1", false], ["profile-zoom", false]]);
  await expectProfile(page, "profile-zoom");

  // En el modo mini, al cambiar de fondo.
  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  await page.setViewportSize({ width: 380, height: 460 });
  await watch(".profile-select");
  await holdSave();
  await page.getByRole("group", { name: "Fondos" }).getByRole("button", { name: "Desenfoque" }).click();
  await saving();
  await expect(page.getByRole("combobox", { name: "Perfil" })).toBeEnabled();
  await release();
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-zoom", mode: "blur" });
  expect(await changes()).toEqual([]);
});

test("pausar no atenúa los botones ni enseña una espera de un instante", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Encender" }).click();
  await expect(page.getByRole("button", { name: "Apagar" })).toBeEnabled();
  await page.evaluate(() => {
    const test = window.__MASKI_TEST__;
    test.standbyDelay = 80;
    test.seen = { opacity: 1, disabled: false, waiting: false };
    const sample = () => {
      const buttons = [...document.querySelectorAll(".stage-bar button, [data-origin]")];
      test.seen.disabled ||= buttons.some((button) => button.disabled);
      test.seen.opacity = Math.min(test.seen.opacity, ...buttons.map((button) => Number(getComputedStyle(button).opacity)));
      test.seen.waiting ||= /Espera…|Actualizando cámara/.test(document.body.textContent);
      requestAnimationFrame(sample);
    };
    sample();
  });
  await page.getByRole("button", { name: "Pausar" }).click();
  await expect(page.getByText("Estás en pausa")).toBeVisible();
  // Bloqueados mientras dura, pero sin que se vea.
  expect(await page.evaluate(() => window.__MASKI_TEST__.seen)).toEqual({ opacity: 1, disabled: true, waiting: false });
  // Una espera larga sí se muestra.
  await page.evaluate(() => { window.__MASKI_TEST__.standbyDelay = 700; });
  await page.getByRole("button", { name: "Volver" }).click();
  await expect(page.getByRole("button", { name: "Espera…" })).toBeDisabled();
  await expect(page.getByText("Lista, nadie te ve todavía")).toBeVisible();
});

test("un solo perfil de inicio, marcado en su diálogo, que no se puede eliminar", async ({ page }) => {
  await mockTauri(page, { profiles: [{ id: "profile-zoom", name: "Zoom" }] });
  await page.goto("/");
  await expectProfile(page, "profile-1");
  const edit = page.getByRole("button", { name: "Editar perfil", exact: true });
  const dialog = page.getByRole("dialog", { name: "Editar perfil" });
  const startup = dialog.getByRole("checkbox", { name: "Abrir Maski siempre con este perfil" });
  const remove = dialog.getByRole("button", { name: "Eliminar perfil", exact: true });
  const save = dialog.getByRole("button", { name: "Guardar cambios" });
  const chip = (id) => page.locator(`[data-profile="${id}"]`);
  const startups = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "save_profile" && call.args.startup !== undefined).map((call) => [call.args.profile.id, call.args.startup]));

  await edit.click();
  await expect(startup).not.toBeChecked();
  await expect(dialog.getByText("Ahora se abre con el último que usaste.")).toBeVisible();
  await expect(remove).toBeEnabled();
  await startup.check();
  await save.click();
  await expect(dialog).not.toBeVisible();
  await expect(chip("profile-1").locator("svg")).toHaveCount(1);
  await expect(chip("profile-zoom").locator("svg")).toHaveCount(0);
  await edit.click();
  await expect(startup).toBeChecked();
  await expect(remove).toBeDisabled();
  await expect(dialog.getByText("Es el perfil de inicio. Para eliminarlo, marca antes otro.")).toBeVisible();
  await page.keyboard.press("Escape");

  // El autoguardado no lo toca.
  await page.getByRole("button", { name: "Voltear", exact: true }).click();
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", mirrorComposition: true });
  expect(await startups()).toEqual([["profile-1", true]]);
  await expect(chip("profile-1").locator("svg")).toHaveCount(1);

  // Marcar otro lo sustituye, y el primero ya se puede eliminar.
  await chip("profile-zoom").click();
  await expect(edit).toBeEnabled();
  await edit.click();
  await expect(dialog.getByText("Ahora se abre con «Reunión».")).toBeVisible();
  await expect(remove).toBeEnabled();
  await startup.check();
  await save.click();
  await expect(dialog).not.toBeVisible();
  await expect(chip("profile-zoom").locator("svg")).toHaveCount(1);
  await expect(chip("profile-1").locator("svg")).toHaveCount(0);
  await assertWindowFits(page);
  await chip("profile-1").click();
  await expect(edit).toBeEnabled();
  await edit.click();
  page.on("dialog", (confirm) => void confirm.accept());
  await remove.click();
  await expect(chip("profile-1")).toHaveCount(0);
  await expectProfile(page, "profile-zoom");
  // También se puede volver a «el último usado».
  await expect(edit).toBeEnabled();
  await edit.click();
  await startup.uncheck();
  await save.click();
  await expect(chip("profile-zoom").locator("svg")).toHaveCount(0);
  expect(await startups()).toEqual([["profile-1", true], ["profile-zoom", true], ["profile-zoom", false]]);
});

test("el modo mini deja la vista previa, los fondos y la pausa, y vuelve", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Encender" }).click();
  await sendPreview(page, "#ff0000");
  await expect.poll(() => previewColor(page)).toBe("red");
  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  await page.setViewportSize({ width: 380, height: 460 });
  await expect(page.getByRole("tablist")).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Perfiles" })).toHaveCount(0);
  // La vista previa no se corta al cambiar de tamaño.
  expect(await previewColor(page)).toBe("red");
  await sendPreview(page, "#0000ff");
  await expect.poll(() => previewColor(page)).toBe("blue");
  const backgrounds = page.getByRole("group", { name: "Fondos" });
  await expect(backgrounds.getByRole("button")).toHaveCount(5);
  await backgrounds.getByRole("button", { name: "Desenfoque" }).click();
  await expect.poll(() => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_processing_options").at(-1).args.options.mode)).toBe("blur");
  const box = await page.getByRole("region", { name: "Vista previa" }).boundingBox();
  expect(box.height).toBeGreaterThan(150);
  for (const name of ["Pausar", "Apagar", "Ampliar"]) await expect(page.getByRole("button", { name })).toBeInViewport({ ratio: 1 });
  await page.getByRole("button", { name: "Pausar" }).click();
  await expect(page.getByText("Estás en pausa")).toBeVisible();
  await page.getByRole("button", { name: "Ampliar" }).click();
  await expect(page.getByRole("tablist")).toHaveCount(1);
  expect(await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_mini_window").at(-1).args)).toEqual({ enabled: false, avatar: false });
});

test("sin miniaturas las expresiones son botones de texto y el modo mini también las tiene", async ({ page }) => {
  // Como veadotube completo 1.0: responde a `thumb`, pero sin imagen.
  const names = ["(off)", "Neutral", "Sonrisa", "Enfocado", "Sorprendido", "Risa"];
  const payload = { connected: true, message: "", groups: [{ id: "expresiones", name: "expresiones", current: "Neutral", expressions: names.map((id) => ({ id, name: id, thumbnail: null })) }] };
  const miniCalls = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_mini_window").map((call) => call.args));
  await mockTauri(page, { profiles: [{ id: "profile-avatar", name: "Avatar", source: "veadotube" }] });
  await page.goto("/");
  await page.getByRole("button", { name: "Encender" }).click();
  const grid = page.getByRole("group", { name: "Expresiones de veadotube" });
  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  // Con la webcam no hay expresiones; al pasar al avatar la ventana pide más alto.
  await page.setViewportSize({ width: 380, height: 460 });
  await expect(grid).toHaveCount(0);
  expect((await miniCalls()).at(-1)).toEqual({ enabled: true, avatar: false });
  await page.getByRole("combobox", { name: "Perfil" }).selectOption("profile-avatar");
  await expect.poll(async () => (await miniCalls()).at(-1)).toEqual({ enabled: true, avatar: true });
  await page.setViewportSize({ width: 380, height: 550 });
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube(payload), payload);
  await expect(grid.getByRole("button")).toHaveCount(6);
  for (const name of names) await expect(grid.getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
  for (const name of ["Apagar", "Pausar", "Desenfoque"]) await expect(page.getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
  expect((await page.getByRole("region", { name: "Vista previa" }).boundingBox()).height).toBeGreaterThan(150);
  await grid.getByRole("button", { name: "Sonrisa" }).click();
  await expect(grid.getByRole("button", { name: "Sonrisa" })).toHaveAttribute("aria-pressed", "true");
  const sent = await page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "set_veadotube_expression").map((call) => call.args));
  expect(sent).toEqual([{ group: "expresiones", expression: "Sonrisa" }]);
  // Con miniaturas caben seis en una fila y el nombre queda para el lector de pantalla.
  const pictured = { ...payload, groups: [{ ...payload.groups[0], expressions: payload.groups[0].expressions.map((item) => ({ ...item, thumbnail: thumbnail(128, 128, "#d9a441") })) }] };
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube(payload), pictured);
  await expect(grid.locator("img")).toHaveCount(6);
  const tops = await grid.getByRole("button").evaluateAll((buttons) => buttons.map((button) => Math.round(button.getBoundingClientRect().top)));
  expect(new Set(tops).size).toBe(1);
  await expect(grid.getByRole("button", { name: "Risa", exact: true })).toBeVisible();
  // En la ventana completa tampoco queda el hueco de la imagen.
  await page.evaluate((payload) => window.__MASKI_TEST__.veadotube(payload), payload);
  await page.getByRole("button", { name: "Ampliar" }).click();
  await page.setViewportSize({ width: 1180, height: 760 });
  await page.getByRole("tab", { name: originTab }).click();
  await expect(grid.getByRole("button")).toHaveCount(6);
  expect((await grid.getByRole("button", { name: "Neutral" }).boundingBox()).height).toBeLessThanOrEqual(40);
});

test("arrastrar no selecciona la ventana y el clic derecho no abre el menú del navegador", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Encender" }).click();
  await sendPreview(page, "#7451aa");
  await expect.poll(() => previewColor(page)).not.toBeNull();
  await page.evaluate(() => {
    window.__menus = [];
    // Después del manejador de la app: anota si alguien lo evitó.
    window.addEventListener("contextmenu", (event) => { window.__menus.push(event.defaultPrevented); event.preventDefault(); });
    window.__drags = [];
    window.addEventListener("dragstart", (event) => window.__drags.push(event.defaultPrevented));
  });
  const selection = () => page.evaluate(() => getSelection().toString().trim());
  const drag = async (from, to) => {
    await page.mouse.move(...from);
    await page.mouse.down();
    await page.mouse.move(...to, { steps: 8 });
    await page.mouse.up();
  };
  const sweep = async () => {
    const { width, height } = page.viewportSize();
    // Desde la vista previa, desde el texto de estado y de vuelta hacia arriba.
    await drag([width / 3, 120], [width - 20, height - 20]);
    const title = await page.getByText("Lista, nadie te ve todavía").boundingBox();
    await drag([title.x + 2, title.y + 4], [width - 20, height - 10]);
    await drag([title.x + title.width - 2, title.y + 4], [20, 90]);
    expect(await selection()).toBe("");
    await page.keyboard.press("Control+a");
    expect(await selection()).toBe("");
  };
  const rightClick = async (locator) => {
    await locator.click({ button: "right" });
    return page.evaluate(() => window.__menus.at(-1));
  };
  await sweep();
  expect(await rightClick(page.locator(".effect-preview"))).toBe(true);
  expect(await rightClick(page.getByRole("tab", { name: "Fondo", exact: true }))).toBe(true);
  // Donde se escribe se sigue pudiendo seleccionar, y pegar con el clic derecho.
  await page.getByRole("button", { name: "Editar perfil" }).click();
  const name = page.getByRole("dialog").getByRole("textbox");
  await name.fill("Reunión larga");
  await name.dblclick({ position: { x: 24, y: 20 } });
  expect(await name.evaluate((input) => input.value.slice(input.selectionStart, input.selectionEnd).trim())).toBe("Reunión");
  expect(await rightClick(name)).toBe(false);
  expect(await rightClick(page.getByRole("dialog").getByRole("heading"))).toBe(true);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  await page.setViewportSize({ width: 380, height: 460 });
  await sweep();
  expect(await rightClick(page.getByRole("button", { name: "Desenfoque" }))).toBe(true);
  expect(await page.evaluate(() => window.__drags.every(Boolean))).toBe(true);
});

test("hasta cuatro fondos fijados quedan siempre en el mismo sitio del modo mini", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  const grid = page.getByRole("group", { name: "Fondos" });
  const pin = (name) => grid.getByRole("button", { name: `Fijar en el modo mini: ${name}`, exact: true });
  const unpin = (name) => grid.getByRole("button", { name: `Quitar del modo mini: ${name}`, exact: true });
  const tile = (name) => grid.getByRole("button", { name, exact: true });
  const mini = async () => {
    await page.getByRole("button", { name: "Modo mini", exact: true }).click();
    await page.setViewportSize({ width: 380, height: 460 });
    return grid.getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.title));
  };
  const expand = async () => {
    await page.getByRole("button", { name: "Ampliar" }).click();
    await page.setViewportSize({ width: 1280, height: 800 });
  };
  // Sin fijados, los primeros y el elegido.
  await tile("Fondo 9").click();
  // El elegido enseña su botón sin pasar el ratón.
  await expect(pin("Fondo 9")).toHaveCSS("opacity", "1");
  expect(await mini()).toEqual(["Desenfoque", "Fondo 0", "Fondo 1", "Fondo 2", "Fondo 9"]);
  await expand();
  // Fijar no cambia el fondo en uso. Con dos, los puestos libres se rellenan.
  for (const name of ["Fondo 7", "Fondo 3"]) await pin(name).click();
  await expect(tile("Fondo 9")).toHaveAttribute("aria-pressed", "true");
  expect(await mini()).toEqual(["Desenfoque", "Fondo 7", "Fondo 3", "Fondo 0", "Fondo 9"]);
  await expand();
  for (const name of ["Fondo 5", "Fondo 1"]) await pin(name).click();
  await expect(page.getByText("4 de 4 fijados. Quita uno para fijar otro.")).toBeVisible();
  await expect(grid.getByRole("button", { name: /^Fijar en el modo mini/ })).toHaveCount(0);
  await assertWindowFits(page);
  const fixed = ["Desenfoque", "Fondo 7", "Fondo 3", "Fondo 5", "Fondo 1"];
  expect(await mini()).toEqual(fixed);
  // Un clic lo pone y el orden no cambia; todos caben.
  await tile("Fondo 5").click();
  await expect(tile("Fondo 5")).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => savedProfile(page)).toMatchObject({ mode: "image", backgroundId: "bg-5" });
  expect(await grid.getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.title))).toEqual(fixed);
  for (const name of fixed) await expect(tile(name)).toBeInViewport({ ratio: 1 });
  // Se recuerdan al volver a abrir Maski.
  await page.reload();
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(unpin("Fondo 7")).toHaveAttribute("aria-pressed", "true");
  // Quitar uno, o eliminar su fondo, libera el puesto.
  await unpin("Fondo 7").click();
  await expect(pin("Fondo 7")).toHaveCount(1);
  page.on("dialog", (dialog) => void dialog.accept());
  await tile("Fondo 3").click();
  await page.getByRole("button", { name: "Eliminar Fondo 3", exact: true }).click();
  await expect(tile("Fondo 3")).toHaveCount(0);
  await pin("Fondo 8").click();
  await pin("Fondo 7").click();
  expect(await mini()).toEqual(["Desenfoque", "Fondo 5", "Fondo 1", "Fondo 8", "Fondo 7"]);
});

test("el modo mini cambia de perfil sin apagar la cámara", async ({ page }) => {
  const long = "Reuniones con clientes y proveedores de los lunes por la mañana";
  await mockTauri(page, { profiles: [{ id: "profile-zoom", name: long, source: "veadotube", mode: "color", color: "#20c040" }] });
  await page.goto("/");
  await page.getByRole("button", { name: "Encender" }).click();
  await page.getByRole("button", { name: "Modo mini", exact: true }).click();
  await page.setViewportSize({ width: 380, height: 460 });
  const select = page.getByRole("combobox", { name: "Perfil" });
  await expect(select).toHaveValue("profile-1");
  await select.selectOption({ label: long });
  await expect(select).toHaveValue("profile-zoom");
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-zoom", mode: "color", color: "#20c040", source: "veadotube" });
  expect((await appliedSources(page)).at(-1)).toMatchObject({ source: "veadotube" });
  // Un nombre largo no empuja «Ampliar» fuera ni ensancha la ventana.
  for (const control of [select, page.getByRole("button", { name: "Ampliar" })]) await expect(control).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.querySelector(".app-shell").scrollWidth <= innerWidth)).toBe(true);
  // Ida y vuelta: la ventana completa marca el mismo perfil y el motor no se reinicia.
  await expect(select).toBeEnabled();
  await select.selectOption("profile-1");
  await expect.poll(() => savedProfile(page)).toMatchObject({ id: "profile-1", mode: "image" });
  await page.getByRole("button", { name: "Ampliar" }).click();
  await expectProfile(page, "profile-1");
  const calls = await page.evaluate(() => window.__MASKI_TEST__.calls.map((call) => call.command));
  expect(calls.filter((command) => command === "start_engine")).toHaveLength(1);
  expect(calls).not.toContain("stop_engine");
});

test("la guía de primer uso avanza sola y no vuelve a aparecer", async ({ page }) => {
  await mockTauri(page, { modelAvailable: false, setupDone: false, system: { virtualCameraDevice: null } });
  await page.goto("/");
  const guide = page.getByRole("region", { name: "Tu cámara, sin distracciones" });
  await expect(guide.locator("code")).toHaveText("sudo ./scripts/load-virtual-camera.sh");
  await expect(guide.locator("[aria-current=step]")).toContainText("Crear la cámara virtual");
  await page.evaluate(() => { window.__MASKI_TEST__.system.virtualCameraDevice = "/dev/video10"; });
  await expect(guide.locator("[aria-current=step]")).toContainText("Descargar el modelo", { timeout: 6000 });
  page.on("dialog", (dialog) => void dialog.accept());
  await guide.getByRole("button", { name: "Ver licencia y descargar" }).click();
  await expect(guide.getByRole("progressbar", { name: "Descarga del modelo" })).toHaveAttribute("value", "40");
  await page.evaluate(() => window.__MASKI_TEST__.releaseDownload());
  await guide.getByRole("button", { name: "Usar desenfoque" }).click();
  await guide.getByRole("button", { name: "Abrir Maski" }).click();
  await expect(guide).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Desenfoque" })).toHaveAttribute("aria-pressed", "true");
  await page.reload();
  await expect(page.getByRole("button", { name: "Encender" })).toBeVisible();
  await expect(guide).toHaveCount(0);
});

test("la guía se puede saltar y no sale si no falta nada", async ({ page, context }) => {
  await mockTauri(page, { modelAvailable: false, setupDone: false });
  await page.goto("/");
  await page.getByRole("button", { name: "Saltar por ahora" }).click();
  await expect(page.getByText("Tu cámara, sin distracciones")).toHaveCount(0);
  const other = await context.newPage();
  await mockTauri(other, { setupDone: false });
  await other.goto("/");
  await expect(other.getByRole("button", { name: "Encender" })).toBeEnabled();
  await expect(other.getByText("Tu cámara, sin distracciones")).toHaveCount(0);
});

test("un modelo de entrada fija se descarga con su licencia y bloquea la calidad", async ({ page }) => {
  await mockTauri(page);
  await page.goto("/");
  await page.getByRole("tab", { name: "Recorte", exact: true }).click();
  await page.getByRole("button", { name: "Ajuste fino" }).click();
  const quality = page.locator("#segmentation-quality");
  await expect(quality).toBeEnabled();
  let license = "";
  page.once("dialog", (dialog) => { license = dialog.message(); void dialog.accept(); });
  const select = page.locator(".model-selector select");
  await select.selectOption("longpipe-large");
  await expect.poll(() => page.evaluate(() => typeof window.__MASKI_TEST__.releaseDownload)).toBe("function");
  await page.evaluate(() => window.__MASKI_TEST__.releaseDownload());
  await expect(select).toHaveValue("longpipe-large");
  expect(license).toContain("licencia MIT");
  await expect(quality).toBeDisabled();
  await expect(page.getByText("Longpipe Large usa siempre 640×400; la calidad sólo cambia los modelos RVM.")).toBeVisible();
});

test("el nombre de un fondo se desliza sólo si no cabe, y se puede cambiar", async ({ page }) => {
  const long = { id: "bg-largo.png", name: "Oficina Zen GreenSoft con vista al jardín", kind: "image", videoHeights: [], videoVariants: [], thumbnailPath: "/library/x.png" };
  await mockTauri(page, { profile: { backgroundId: long.id } });
  await page.addInitScript((extra) => { window.__MASKI_TEST__.extraBackgrounds = extra; }, [long, { ...long, id: "bg-corto.png", name: "Mar" }]);
  await page.goto("/");
  const card = page.locator(".selected-background");
  // En la tarjeta del elegido se lee entero, sin puntos suspensivos.
  const full = card.getByText(long.name, { exact: true });
  await expect(full).toBeVisible();
  expect(await full.evaluate((element) => element.scrollWidth <= element.clientWidth && element.scrollHeight <= element.clientHeight)).toBe(true);

  // El final de la animación: el desplazamiento que deja ver la última letra.
  const shift = (name) => tile(page, name).locator(".tile-name > span").evaluate((text) => {
    const [animation] = text.getAnimations();
    if (!animation) return null;
    animation.pause();
    animation.currentTime = animation.effect.getComputedTiming().delay + animation.effect.getComputedTiming().duration - 1;
    const gap = text.parentElement.getBoundingClientRect().right - text.getBoundingClientRect().right;
    return { moved: new DOMMatrix(getComputedStyle(text).transform).e, gap };
  });
  expect(await shift(long.name)).toBeNull();
  await tile(page, long.name).hover();
  const slid = await shift(long.name);
  expect(slid.moved).toBeLessThan(-50);
  expect(Math.abs(slid.gap)).toBeLessThan(1.5);
  await tile(page, "Mar").hover();
  expect((await shift("Mar")).moved).toBe(0);

  // Cambiarlo: Escape lo deja igual, un fallo conserva lo escrito y Enter lo guarda.
  const renames = () => page.evaluate(() => window.__MASKI_TEST__.calls.filter((call) => call.command === "rename_background_image").map((call) => call.args));
  const pencil = card.getByRole("button", { name: /^Cambiar el nombre de/ });
  const field = card.getByRole("textbox", { name: "Nombre del fondo" });
  await pencil.click();
  await expect(field).toBeFocused();
  await expect(field).toHaveValue(long.name);
  await field.fill("Otro");
  await page.keyboard.press("Escape");
  await expect(full).toBeVisible();
  await expect(pencil).toBeFocused();
  expect(await renames()).toEqual([]);
  await pencil.click();
  await field.fill("Repetido");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toContainText("No se pudo guardar el nombre");
  await expect(field).toHaveValue("Repetido");
  await field.fill("  Zen GreenSoft ");
  await card.getByRole("button", { name: "Guardar el nombre" }).click();
  await expect(card.getByText("Zen GreenSoft", { exact: true })).toBeVisible();
  await expect(tile(page, "Zen GreenSoft")).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect((await renames()).at(-1)).toEqual({ backgroundId: long.id, library: "background", name: "Zen GreenSoft" });
  await assertWindowFits(page);
});

test("los nombres largos no ensanchan el panel Fondo", async ({ page }) => {
  const id = "bg-largo.video";
  const name = "gemini generated video 32ee31af 7c51 4b0e 9d42 sala cyberpunk con ventanas de noche en bucle";
  await mockTauri(page, { profile: { backgroundId: id, standbyBackgroundId: id } });
  await page.addInitScript(({ id, name }) => {
    window.__MASKI_TEST__.extraBackgrounds = [{ id, name, kind: "video", videoHeights: [720], durationSeconds: 10, thumbnailPath: "/library/x.png",
      videoVariants: [{ resolution: "720", width: 1280, height: 720 }] }];
  }, { id, name });
  await page.goto("/");
  const card = page.locator(".selected-background");
  for (const width of [1280, 960]) {
    await page.setViewportSize({ width, height: 640 });
    await expect(card.getByText(name)).toBeVisible();
    // Nada desborda, ni siquiera oculto: el foco podría desplazar el panel.
    expect(await page.locator("#settings-panel").evaluate((panel) => [panel, ...panel.querySelectorAll(".background-section, .background-settings, .selected-background")]
      .filter((element) => element.scrollWidth > element.clientWidth).map((element) => element.className))).toEqual([]);
    const right = await card.evaluate((element) => element.getBoundingClientRect().right);
    for (const control of [card.getByRole("combobox"), card.getByRole("button", { name: `Eliminar ${name}` })]) {
      const box = await control.boundingBox();
      expect(box.x + box.width).toBeLessThanOrEqual(right);
    }
  }
});
