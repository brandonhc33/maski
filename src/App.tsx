import { useRef, useState, type KeyboardEvent } from "react";
import { RefreshCw, SlidersHorizontal } from "lucide-react";
import { BackgroundTab } from "./components/BackgroundTab";
import { Preview } from "./components/Preview";
import { ProfileBar } from "./components/ProfileBar";
import { QuickBar } from "./components/QuickBar";
import { SegmentationTab } from "./components/SegmentationTab";
import { SettingsDialog } from "./components/SettingsDialog";
import { SourceTab } from "./components/SourceTab";
import { StageBar } from "./components/StageBar";
import { WindowControls } from "./components/WindowControls";
import { useBackgrounds } from "./hooks/useBackgrounds";
import { useEngine } from "./hooks/useEngine";
import { useProfiles } from "./hooks/useProfiles";
import { useTheme } from "./hooks/useTheme";

const allTabs = ["fondo", "recorte", "origen"] as const;
type Tab = (typeof allTabs)[number];

function App() {
  const profiles = useProfiles();
  const library = useBackgrounds(profiles.options, profiles.updateOptions);
  const runtime = useEngine(profiles, library);
  const [theme, setTheme] = useTheme();
  const [activeTab, setActiveTab] = useState<Tab>("fondo");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const panelRef = useRef<HTMLDivElement>(null);
  // Con veadotube no hay webcam ni modelo: «Recorte» no aplica. Si estaba
  // abierta, pasa a la del origen, donde están las opciones del avatar.
  const avatar = runtime.engine.source === "veadotube";
  const tabs = avatar ? allTabs.filter((tab) => tab !== "recorte") : allTabs;
  if (avatar && activeTab === "recorte") setActiveTab("origen");
  const tabNames: Record<Tab, string> = { fondo: "Fondo", recorte: "Recorte", origen: avatar ? "Avatar" : "Cámara" };

  function selectTab(tab: Tab) {
    setActiveTab(tab);
    panelRef.current?.scrollTo(0, 0);
  }
  function onTabKey(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let next: number;
    if (event.key === "ArrowRight") next = (index + 1) % tabs.length;
    else if (event.key === "ArrowLeft") next = (index + tabs.length - 1) % tabs.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = tabs.length - 1;
    else return;
    event.preventDefault();
    selectTab(tabs[next]);
    tabRefs.current[next]?.focus();
  }

  return <main className="app-shell">
    <header className="topbar" data-tauri-drag-region>
      <div className="title-lockup" data-tauri-drag-region>
        <img src="/brand/maski-simbolo.png" alt="" /><h1>Maski</h1>
      </div>
      <ProfileBar profiles={profiles} models={runtime.models} />
      <div className="topbar-actions">
        <button className="icon-button" onClick={() => void runtime.refresh()} disabled={runtime.busy} title="Actualizar todo" aria-label="Actualizar todo">
          <RefreshCw size={17} className={runtime.busy ? "spin" : ""} />
        </button>
        <button className="icon-button" onClick={() => setSettingsOpen(true)} title="Configuración" aria-label="Configuración" aria-haspopup="dialog">
          <SlidersHorizontal size={18} />
        </button>
        <WindowControls />
      </div>
    </header>
    <div className="content-grid">
      <div className="preview-column">
        <Preview runtime={runtime} optionsError={profiles.optionsError} />
        <StageBar profiles={profiles} runtime={runtime} library={library} />
        <QuickBar profiles={profiles} runtime={runtime} onOpenOrigin={() => selectTab("origen")} />
      </div>
      <aside className="control-panel" aria-label="Ajustes de efectos">
        <div className="panel-tabs" role="tablist" aria-label="Ajustes">
          {tabs.map((tab, index) => <button key={tab} ref={(element) => { tabRefs.current[index] = element; }} id={`tab-${tab}`} role="tab"
            aria-selected={activeTab === tab} aria-controls="settings-panel" tabIndex={activeTab === tab ? 0 : -1}
            onClick={() => selectTab(tab)} onKeyDown={(event) => onTabKey(event, index)}>{tabNames[tab]}</button>)}
        </div>
        <div id="settings-panel" role="tabpanel" aria-labelledby={`tab-${activeTab}`} ref={panelRef} className={`panel-scroll ${activeTab === "fondo" ? "background-panel" : ""}`} tabIndex={0}>
          {activeTab === "fondo" && <BackgroundTab profiles={profiles} library={library} />}
          {activeTab === "recorte" && <SegmentationTab profiles={profiles} runtime={runtime} />}
          {activeTab === "origen" && <SourceTab profiles={profiles} runtime={runtime} />}
        </div>
      </aside>
    </div>
    {settingsOpen && <SettingsDialog theme={theme} onThemeChange={setTheme} onClose={() => setSettingsOpen(false)} />}
  </main>;
}

export default App;
