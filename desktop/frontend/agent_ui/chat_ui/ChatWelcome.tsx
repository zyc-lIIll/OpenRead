import "./chat.css";

export function ChatWelcome() {
  return <div className="chat-welcome">
    <span className="chat-welcome-mark" aria-hidden="true">
      <img className="brand-mark-light" src={new URL("../../app_ui/assets/openread-logo.png", import.meta.url).href} alt="" />
      <img className="brand-mark-dark" src={new URL("../../app_ui/assets/openread-logo-dark.png", import.meta.url).href} alt="" />
    </span>
    <p>今天能为你做些什么？</p>
  </div>;
}
