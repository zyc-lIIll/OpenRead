# Annotation UI

`agent_ui/annotation_ui/` owns only the floating annotation window: quote header, drag/resize handles, collapse, and delete controls. `AnnotationWindow.tsx` composes the shared OpenRead chat component from [`../chat_ui/`](../chat_ui/README.md); it does not render messages or the composer itself.

## Interface and behavior

Reader owns annotation sessions, anchors, and lifecycle. It opens the window from a PDF selection or selected text in an Explanation/Annotation message, and passes the quoted text, label, bounds, chat connection, model settings, and callbacks. The window can move and resize across the Source and Explanation panes. A collapsed session stays mounted so generation continues and its anchor remains available for reopening.

PDF annotations leave a subtle mark on the original selection and a numbered marker in the left gutter while the anchor is visible in the active PDF. Nearby marks merge into a count marker and discussion list; a single annotation still displays `1`. Chat-message annotations place the marker beside the selected message text and group nearby selections within the same message. Confirmed deletion removes that annotation and its nested chat annotations; Source removal removes its PDF annotations. Cleanup failures remain retryable. All session, message, anchor, and window-position data is runtime-only.

`AnnotationWindow` receives a generic PDF or chat-message anchor indirectly through Reader-provided quote/label props. Its shared `ChatSession` handles messages, model selection, generation, cancellation, citations, and nested text selection. The current annotation chat routes to the existing Explanation backend; a dedicated Annotation Agent, note extraction, attachments, and persistence are not implemented.

PDF selection details are in [`../../source/PDF/README.md`](../../source/PDF/README.md). Chat-message selection and rendering are described in [`../chat_ui/README.md`](../chat_ui/README.md); the local thread protocol and Explanation route are documented in the backend [`agent README`](../../../backend/agent/README.md).
