# Annotation UI

`agent_ui/annotation_ui/` owns the floating-window shell for a Source annotation. It does not render chat messages: `AnnotationWindow.tsx` composes the shared [`../chat_ui/`](../chat_ui/README.md) `ChatKitChat` component and owns the annotation-specific quote header, drag/resize behavior, and collapse control.

## Current interface

`AnnotationWindow` receives the PDF selection anchor, window position and bounds, ChatKit connection/model settings, and callbacks for close, move/resize, thread changes, citations, and handoff. Reader owns annotation sessions and the numbered markers in its empty left gutter. ChatKit remains mounted while the window is collapsed so the same conversation can be reopened.

The current entry is PDF Source text selection only. Its small “向 OpenRead 提问” action is created by the PDF viewer callback; the window can move and resize across the Source and Explanation workspace. The marker is visible only while the anchor is in the active PDF's visible page area. Session, screen position, and marker state are in memory and are cleared when the app exits or the source is removed.

## Current limits

There is no Annotation Agent/backend, note extraction or `comment` / `question` persistence. The floating chat currently routes through the existing ChatKit connection, which invokes the Explanation backend. ChatKit is an iframe and currently exposes no selected-message text callback, so exact text selection inside Explanation or Annotation replies is not wired. Other source formats, page/image selection, and attachments are not implemented.

The PDF viewer provides the selection anchor contract in [`../../source/PDF/README.md`](../../source/PDF/README.md). Shared ChatKit behavior and the current Explanation service route are documented in [`../chat_ui/README.md`](../chat_ui/README.md) and the backend [`agent/chatkit.rs` module](../../../backend/agent/README.md).
