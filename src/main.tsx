import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { preventBrowserGestures } from "./lib/desktopWindow";
import "@fontsource-variable/figtree/wght.css";
import "./styles.css";

preventBrowserGestures();
ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
