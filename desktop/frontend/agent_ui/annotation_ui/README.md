# Annotation UI

`agent_ui/annotation_ui/` owns only the floating annotation window: quote header, drag/resize handles, collapse, and delete controls. `AnnotationWindow.tsx` composes the shared OpenRead chat component from [`../chat_ui/`](../chat_ui/README.md); it does not render messages or the composer itself.

## Interface and behavior

Reader owns annotation sessions, anchors, and lifecycle. It opens the window from a PDF selection or selected text in an Explanation/Annotation message, and passes the quoted text, label, bounds, chat connection, model settings, and callbacks. The window can move and resize across the Source and Explanation panes. A collapsed session stays mounted so generation continues and its anchor remains available for reopening.

PDF annotations leave a subtle mark on the original selection and a numbered marker beside the Source's left edge while the anchor is visible in the active PDF; the marker area has no drawn separator. Nearby marks merge by rendered vertical position and open a discussion list; a single annotation still displays `1`. Chat-message annotations place the marker at the left edge of the corresponding message row and group nearby selections by rendered position. Confirmed deletion removes that annotation and its nested chat annotations; Source removal removes its PDF annotations. Cleanup failures remain retryable. All session, message, anchor, and window-position data is runtime-only.

`AnnotationWindow` receives a PDF or chat-message anchor through Reader-provided context props. Its shared `ChatSession` handles messages, model selection, generation, cancellation, citations, and nested text selection. It starts the dedicated Annotation Agent when creating its ChatKit thread. The first user bubble stays unchanged while the backend adds the selected excerpt as hidden model input; later turns send only the user's new message. Note extraction, attachments, and cross-run persistence are not implemented.

PDF selection details are in [`../../source/PDF/README.md`](../../source/PDF/README.md). Chat-message selection and rendering are described in [`../chat_ui/README.md`](../chat_ui/README.md); Annotation context and its local thread route are documented in the backend [Annotation README](../../../backend/agent/annotation/README.md).
