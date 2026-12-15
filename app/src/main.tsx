import React, { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/600.css";
import "@fontsource/jetbrains-mono/700.css";
import "./App.css";
import { Pane } from "./pane/Pane";
import { MainWindow } from "./main-window/MainWindow";
import { Toast } from "./toast/Toast";
import { initTheme } from "./theme";

initTheme();

type Route = "toast" | "main" | "pane";

function currentRoute(): Route {
  const hash = location.hash;
  if (hash === "#/toast") return "toast";
  if (/^#\/main(\?|$)/.test(hash)) return "main";
  return "pane";
}

function Router() {
  const [route, setRoute] = useState<Route>(currentRoute);

  useEffect(() => {
    const onChange = () => setRoute(currentRoute());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);

  useEffect(() => {
    document.body.dataset.route = route;
  }, [route]);

  if (route === "toast") return <Toast />;
  return route === "main" ? <MainWindow /> : <Pane />;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Router />
  </React.StrictMode>,
);
