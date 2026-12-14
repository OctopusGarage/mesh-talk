// Apply to the actual scroll container. A root rule cannot suppress a pane's
// local rubber band, and "contain" only stops chaining to its parent.
// Leave wheel, momentum and keyboard scrolling to the WebView.
export const PANE_OVERSCROLL = "overscroll-none";
