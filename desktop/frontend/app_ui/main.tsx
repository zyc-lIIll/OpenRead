import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Settings, type Theme } from "./settings";
import { Reader, type ArchiveBootstrap } from "./reader";
import { call, errorMessage } from "./commands";
import { signedOut, type ChatGptAccountStatus } from "./chatgpt";
import { listChatModels, readDefaultModels, readDefaultReasoningEffort, refreshChatGptModels, saveDefaultModels, saveDefaultReasoningEffort, type DefaultModels, type ModelCatalogs, type ModelSource, type ReasoningEffort } from "./models";
import "./theme.css";

const MODEL_SOURCE_KEY = "openread-model-source";
const BADGE_OPACITY_KEY = "openread-badge-opacity";

function initialTheme(): Theme {
  const saved = localStorage.getItem("openread-theme");
  if (saved === "dark") return "black";
  if (saved === "light") return "white";
  return saved === "black" || saved === "white" || saved === "warm" || saved === "system" ? saved : "system";
}

function App() {
  const [page, setPage] = useState<"welcome" | "reader" | "settings">("welcome");
  const [startupArchive, setStartupArchive] = useState<ArchiveBootstrap>();
  const [startupArchiveLoaded, setStartupArchiveLoaded] = useState(false);
  const [theme, setTheme] = useState<Theme>(initialTheme);
  const [badgeOpacity, setBadgeOpacity] = useState(() => {
    const saved = Number(localStorage.getItem(BADGE_OPACITY_KEY));
    return saved >= 20 && saved <= 100 ? saved : 72;
  });
  const [notice, setNotice] = useState("");
  const [account, setAccount] = useState<ChatGptAccountStatus>(signedOut);
  const [accountStatusReady, setAccountStatusReady] = useState(false);
  const [defaultModels, setDefaultModels] = useState<DefaultModels>(readDefaultModels);
  const [defaultReasoningEffort, setDefaultReasoningEffort] = useState<ReasoningEffort>(readDefaultReasoningEffort);
  const [modelCatalogs, setModelCatalogs] = useState<ModelCatalogs>({
    api: { models: [], loading: true, error: "" },
    chatgpt: { models: [], loading: true, error: "" },
  });
  const [modelSourceChoice, setModelSourceChoice] = useState<ModelSource | null>(() => {
    const saved = localStorage.getItem(MODEL_SOURCE_KEY);
    return saved === "api" || saved === "chatgpt" ? saved : null;
  });
  const modelSource = modelSourceChoice ?? "api";
  const [authError, setAuthError] = useState("");
  const [authBusy, setAuthBusy] = useState(false);
  const [remoteDisconnectNeeded, setRemoteDisconnectNeeded] = useState(false);
  const authSequence = useRef(0);
  const cancelRequested = useRef(false);
  const apiEntryChosen = useRef(false);
  const catalogSequence = useRef<Record<ModelSource, number>>({ api: 0, chatgpt: 0 });
  const chatGptRefreshes = useRef(new Map<string, Promise<void>>());
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem("openread-theme", theme);
  }, [theme]);

  useEffect(() => {
    document.documentElement.style.setProperty("--badge-opacity", `${badgeOpacity}%`);
    localStorage.setItem(BADGE_OPACITY_KEY, String(badgeOpacity));
  }, [badgeOpacity]);

  useEffect(() => saveDefaultModels(defaultModels), [defaultModels]);
  useEffect(() => saveDefaultReasoningEffort(defaultReasoningEffort), [defaultReasoningEffort]);

  function setDefaultModel(source: ModelSource, preferenceKey: string) {
    setDefaultModels((current) => {
      const next = { ...current };
      if (preferenceKey) next[source] = preferenceKey;
      else delete next[source];
      return next;
    });
  }

  function selectModelSource(source: ModelSource) {
    localStorage.setItem(MODEL_SOURCE_KEY, source);
    setModelSourceChoice(source);
  }

  function applyAccountStatus(status: ChatGptAccountStatus) {
    setAccount(status);
    if (status.state !== "signedIn" || !status.account?.planGranted) {
      fallBackToApi();
      setModelCatalogs((current) => ({
        ...current,
        chatgpt: { ...current.chatgpt, models: [], loading: false, error: "" },
      }));
    }
  }

  function openSettings() {
    setPage("settings");
    const sequence = authSequence.current;
    void call<ChatGptAccountStatus>("chatgpt_account_status")
      .then((status) => {
        if (sequence !== authSequence.current) return;
        applyAccountStatus(status);
      })
      .catch(() => {});
  }

  async function loadModelCatalog(source: ModelSource) {
    const sequence = ++catalogSequence.current[source];
    setModelCatalogs((current) => ({
      ...current,
      [source]: { ...current[source], loading: current[source].models.length === 0, error: "" },
    }));
    try {
      const models = await listChatModels(source);
      if (sequence !== catalogSequence.current[source]) return;
      setModelCatalogs((current) => ({ ...current, [source]: { models, loading: false, error: "" } }));
    } catch (err) {
      if (sequence !== catalogSequence.current[source]) return;
      setModelCatalogs((current) => ({
        ...current,
        [source]: { ...current[source], loading: false, error: errorMessage(err) },
      }));
    }
  }

  function refreshChatGptCatalog(registrationId = account.account?.registrationId ?? "signedOut"): Promise<void> {
    const key = `${registrationId}:${authSequence.current}`;
    const pending = chatGptRefreshes.current.get(key);
    if (pending) return pending;
    const sequence = ++catalogSequence.current.chatgpt;
    const authVersion = authSequence.current;
    const request = (async () => {
      try {
        await refreshChatGptModels();
        const models = await listChatModels("chatgpt");
        if (sequence === catalogSequence.current.chatgpt) {
          setModelCatalogs((current) => ({ ...current, chatgpt: { models, loading: false, error: "" } }));
        }
      } catch (err) {
        const message = errorMessage(err);
        try {
          const models = await listChatModels("chatgpt");
          if (sequence === catalogSequence.current.chatgpt) {
            setModelCatalogs((current) => ({ ...current, chatgpt: { models, loading: false, error: message } }));
          }
        } catch {
          if (sequence === catalogSequence.current.chatgpt) {
            setModelCatalogs((current) => ({ ...current, chatgpt: { ...current.chatgpt, loading: false, error: message } }));
          }
        }
        throw err;
      } finally {
        if (sequence === catalogSequence.current.chatgpt && authVersion === authSequence.current) {
          try {
            const status = await call<ChatGptAccountStatus>("chatgpt_account_status");
            if (authVersion === authSequence.current) {
              applyAccountStatus(status);
            }
          } catch {
            // Keep the user's saved model source if local account status is unavailable.
          }
        }
      }
    })();
    let tracked: Promise<void>;
    tracked = request.finally(() => {
      if (chatGptRefreshes.current.get(key) === tracked) chatGptRefreshes.current.delete(key);
    });
    chatGptRefreshes.current.set(key, tracked);
    return tracked;
  }

  async function refreshApiCatalog() {
    await loadModelCatalog("api");
  }

  async function retryModelCatalog(source: ModelSource) {
    if (source === "api") return loadModelCatalog(source);
    try {
      await refreshChatGptCatalog(account.account?.registrationId);
    } catch {
      // The shared catalog state keeps and displays the last successful list.
    }
  }

  function fallBackToApi() {
    if (modelSourceChoice === "chatgpt") selectModelSource("api");
    else setModelSourceChoice("api");
  }

  useEffect(() => {
    const sequence = authSequence.current;
    void loadModelCatalog("api");
    call<ChatGptAccountStatus>("chatgpt_account_status")
      .then((status) => {
        if (sequence !== authSequence.current) return;
        applyAccountStatus(status);
        setAccountStatusReady(true);
        if (status.state === "signedIn" && status.account?.planGranted) {
          if (modelSourceChoice === null) selectModelSource("chatgpt");
        }
        if (status.state === "signedIn" && !apiEntryChosen.current) setPage("reader");
        void loadModelCatalog("chatgpt")
          .then(() => refreshChatGptCatalog(status.account?.registrationId))
          .catch(() => {});
      })
      .catch((err) => {
        if (sequence === authSequence.current) {
          setAccountStatusReady(true);
          setAuthError(errorMessage(err));
          void loadModelCatalog("chatgpt");
        }
      });
  }, []);

  function notify(message: string) {
    window.clearTimeout(timer.current);
    setNotice(message);
    timer.current = window.setTimeout(() => setNotice(""), 3200);
  }

  useEffect(() => {
    let active = true;
    void call<ArchiveBootstrap | null>("get_startup_acr").then((archive) => {
      if (!active) return;
      if (archive) {
        setStartupArchive(archive);
        setPage("reader");
      }
    }).catch((err) => {
      if (active) notify(errorMessage(err));
    }).finally(() => {
      if (active) setStartupArchiveLoaded(true);
    });
    return () => { active = false; };
  }, []);

  async function signIn(registrationId?: string, requestPlanConsent = false) {
    if (authBusy) return;
    const sequence = ++authSequence.current;
    const fromWelcome = page === "welcome";
    cancelRequested.current = false;
    setAuthBusy(true);
    setAuthError("");
    setAccount((status) => ({ ...status, signInPending: true }));
    try {
      const status = await call<ChatGptAccountStatus>("chatgpt_sign_in", { registrationId, requestPlanConsent });
      if (sequence !== authSequence.current) return;
      applyAccountStatus(status);
      void loadModelCatalog("chatgpt")
        .then(() => refreshChatGptCatalog(status.account?.registrationId))
        .catch(() => {});
      if (!cancelRequested.current && status.state === "signedIn" && status.account?.planGranted) selectModelSource("chatgpt");
      else if (cancelRequested.current) selectModelSource("api");
      else fallBackToApi();
      setRemoteDisconnectNeeded(false);
      if (fromWelcome && !apiEntryChosen.current && !cancelRequested.current) setPage("reader");
    } catch (err) {
      if (sequence !== authSequence.current) return;
      if (!cancelRequested.current) setAuthError(errorMessage(err));
      try {
        const status = await call<ChatGptAccountStatus>("chatgpt_account_status");
        if (sequence === authSequence.current) {
          applyAccountStatus(status);
        }
      } catch {
        if (sequence === authSequence.current) {
          setAccount((status) => ({ ...status, signInPending: false }));
        }
      }
    } finally {
      if (sequence === authSequence.current) setAuthBusy(false);
    }
  }

  async function cancelSignIn() {
    cancelRequested.current = true;
    selectModelSource("api");
    const ownsSignIn = authBusy;
    const sequence = ownsSignIn ? authSequence.current : ++authSequence.current;
    if (!ownsSignIn) setAuthBusy(true);
    try {
      await call("chatgpt_cancel_sign_in");
      if (!ownsSignIn) {
        for (let attempt = 0; attempt < 200; attempt++) {
          await new Promise((resolve) => window.setTimeout(resolve, 100));
          const status = await call<ChatGptAccountStatus>("chatgpt_account_status");
          if (sequence !== authSequence.current) return;
          setAccount(status);
          selectModelSource("api");
          if (!status.signInPending) return;
        }
        if (sequence === authSequence.current) setAuthError("取消仍在处理中，请稍后刷新账号状态。");
      }
    } catch (err) {
      if (sequence === authSequence.current) {
        cancelRequested.current = false;
        setAuthError(errorMessage(err));
      }
    } finally {
      if (!ownsSignIn && sequence === authSequence.current) setAuthBusy(false);
    }
  }

  async function changeModelSource(enabled: boolean) {
    if (!enabled) {
      selectModelSource("api");
      return;
    }
    if (authBusy || !accountStatusReady) return;
    const sequence = ++authSequence.current;
    setAuthBusy(true);
    setAuthError("");
    try {
      const status = await call<ChatGptAccountStatus>("chatgpt_account_status");
      if (sequence !== authSequence.current) return;
      applyAccountStatus(status);
      if (status.state === "signedIn" && status.account?.planGranted) {
        selectModelSource("chatgpt");
        return;
      }
      fallBackToApi();
      if (status.state === "signedIn" && status.account) {
        await signIn(status.account.registrationId, true);
      } else if (status.state === "reauthRequired") {
        await signIn(status.account?.registrationId, !!status.account?.registrationId);
      } else if (status.state === "signedOut") {
        await signIn();
      }
    } catch (err) {
      if (sequence === authSequence.current) {
        setAuthError(errorMessage(err));
      }
    } finally {
      if (sequence === authSequence.current) setAuthBusy(false);
    }
  }

  function reLogin() {
    const accountId = account.account?.registrationId;
    const requestPlanConsent = account.state === "signedIn" && account.account?.planGranted === false;
    void signIn(accountId, requestPlanConsent);
  }

  async function signOut() {
    if (authBusy) return;
    const sequence = ++authSequence.current;
    setAuthBusy(true);
    setAuthError("");
    try {
      const result = await call<{ status: ChatGptAccountStatus; remoteRevoked: boolean }>("chatgpt_sign_out");
      if (sequence !== authSequence.current) return;
      applyAccountStatus(result.status);
      void loadModelCatalog("chatgpt");
      selectModelSource("api");
      setRemoteDisconnectNeeded(!result.remoteRevoked);
      notify(result.remoteRevoked ? "已退出 ChatGPT。" : "已退出本机账号；远程令牌吊销未确认。");
    } catch (err) { if (sequence === authSequence.current) setAuthError(errorMessage(err)); }
    finally { if (sequence === authSequence.current) setAuthBusy(false); }
  }

  return <>
    {page === "welcome" && <main className="welcome">
      <div className="welcome-mark" aria-hidden="true">
        <img className="brand-mark-light" src={new URL("./assets/openread-logo.png", import.meta.url).href} alt="" />
        <img className="brand-mark-dark" src={new URL("./assets/openread-logo-dark.png", import.meta.url).href} alt="" />
      </div>
      <h1>OpenRead</h1>
      <div className="welcome-actions">
        <button className="primary" disabled={authBusy || !accountStatusReady}
          onClick={() => void signIn(account.state === "reauthRequired" ? account.account?.registrationId : undefined)}>
          {authBusy ? "正在等待 ChatGPT 授权…" : !accountStatusReady ? "正在读取账号状态…" : account.state === "reauthRequired" ? "重新登录 ChatGPT" : "Sign in with ChatGPT"}
        </button>
        {account.signInPending && <button onClick={() => void cancelSignIn()}>取消登录</button>}
        <button onClick={() => { apiEntryChosen.current = true; setPage("reader"); notify("可稍后在设置中添加 API 服务商。"); }}>使用 API Key</button>
      </div>
      {account.state === "reauthRequired" && account.account && <p className="muted welcome-error">
        {account.account.name || account.account.email || "已保存的 ChatGPT 账号"} 需要重新登录。
      </p>}
      {authError && <p className="error welcome-error" role="alert">{authError}</p>}
      <p>可以先进入阅读台，稍后再配置 AI。</p>
    </main>}
    {page !== "welcome" && startupArchiveLoaded && <Reader hidden={page !== "reader"} openSettings={openSettings}
      modelSource={modelSource} defaultModels={defaultModels} defaultReasoningEffort={defaultReasoningEffort}
      modelCatalog={modelCatalogs[modelSource]} reloadModelCatalog={retryModelCatalog} theme={theme} archive={startupArchive} />}
    {page === "settings" && <Settings back={() => setPage("reader")} theme={theme} setTheme={setTheme}
      badgeOpacity={badgeOpacity} setBadgeOpacity={setBadgeOpacity}
      account={account} accountStatusReady={accountStatusReady} modelSource={modelSource} changeModelSource={changeModelSource}
      defaultModels={defaultModels} setDefaultModel={setDefaultModel} defaultReasoningEffort={defaultReasoningEffort}
      setDefaultReasoningEffort={setDefaultReasoningEffort}
      modelCatalogs={modelCatalogs} refreshApiCatalog={refreshApiCatalog} refreshChatGptCatalog={refreshChatGptCatalog}
      authError={authError} authBusy={authBusy} signIn={signIn} reLogin={reLogin}
      cancelSignIn={cancelSignIn} signOut={signOut} remoteDisconnectNeeded={remoteDisconnectNeeded} />}
    {notice && <div className="toast" role="status">{notice}</div>}
  </>;
}

createRoot(document.getElementById("root")!).render(<App />);
