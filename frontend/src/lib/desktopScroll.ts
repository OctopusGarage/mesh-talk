// Keep the app's own scroll panes from chaining an exhausted wheel or trackpad
// gesture into the WebView. `html` and `body` lock document scrolling, so an
// exhausted pane otherwise hands the gesture to the native view, which
// rubber-bands like a web page. `overscroll-behavior` is the platform boundary:
// the browser engine stops the gesture itself, so gestures that still have
// somewhere to go in a nested pane are never consumed by application code.

/**
 * The Tailwind class for an app-owned scroll pane. `contain` stops scroll chaining
 * and bounce at this pane while a nested pane with somewhere to scroll keeps
 * receiving the gesture; `none` would also disable local pull-to-refresh and
 * overscroll affordances, which a desktop pane does not use.
 */
export const PANE_OVERSCROLL = "overscroll-contain";
