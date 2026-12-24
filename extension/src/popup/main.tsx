import { createRoot } from "react-dom/client";
import { useEffect, useState } from "react";
import { StatusCard } from "../components/StatusCard";
import { agentRequest } from "../services/agent";
import type { AgentInfo } from "../types";

function App() {
  const [info, setInfo] = useState<AgentInfo | null>(null);
  const run = (type: "agent/status" | "agent/connect" | "agent/disconnect") =>
    agentRequest({ type }).then(setInfo);

  useEffect(() => {
    run("agent/status");
  }, []);

  return (
    <div>
      <h3 style={{ marginTop: 0 }}>Easy Remote Connect</h3>
      <StatusCard info={info} />
      <button onClick={() => run("agent/connect")} disabled={!!info?.linked}>Connect</button>
      <button onClick={() => run("agent/disconnect")} disabled={!info?.linked}>Disconnect</button>
      <p>
        <button onClick={() => chrome.tabs.create({ url: chrome.runtime.getURL("src/controller/index.html") })}>
          Open controller
        </button>
      </p>
      <p>
        <button onClick={() => chrome.tabs.create({ url: "http://127.0.0.1:47820/" })}>
          Open this PC's agent dashboard
        </button>
      </p>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<App />);
