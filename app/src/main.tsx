import React, { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/600.css";
import "@fontsource/jetbrains-mono/700.css";
import "./App.css";
import { Pane } from "./pane/Pane";
import { Toast } from "./toast/Toast";
import { initTheme } from "./theme";

initTheme();

type Route = "toast" | "pane";

function currentRoute(): Route {
  return location.hash === "#/toast" ? "toast" : "pane";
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

  return route === "toast" ? <Toast /> : <Pane />;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <Router />
  </React.StrictMode>,
);
