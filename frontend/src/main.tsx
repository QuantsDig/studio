import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App, { preloadScreen, preloadScreensWhenIdle } from "./App";
import { watchForNewBuild } from "./newBuild";

// The opened screen's file now, the others once it is drawn (App.tsx).
preloadScreen(location.pathname);
preloadScreensWhenIdle();
watchForNewBuild();

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
