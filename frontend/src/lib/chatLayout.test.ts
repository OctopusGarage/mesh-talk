// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import {
  rememberWorkspaceRow,
  resumeWorkspaceRow,
  visibleInPane,
  workspacePosition,
} from "./chatLayout";
afterEach(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, "elementFromPoint");
});
function workspace() {
  vi.stubGlobal("CSS", { escape: encodeURIComponent });
  const pane = document.body.appendChild(document.createElement("section"));
  pane.tabIndex = -1;
  pane.dataset.activeWorkspace = "true";
  const list = pane.appendChild(document.createElement("div"));
  Object.defineProperty(list, "clientHeight", { value: 120 });
  const row = list.appendChild(document.createElement("input"));
  row.dataset.workspaceRow = "draft";
  row.value = "current";
  for (const el of [row, list, pane])
    el.getBoundingClientRect = () => new DOMRect(10, 10, 100, 100);
  pane.focus();
  return { pane, row, list };
}
it("restores selection after partial loading without stealing focus from another pane", () => {
  const { pane, row, list } = workspace();
  row.setSelectionRange(1, 4, "backward");
  rememberWorkspaceRow(pane, row);
  row.setSelectionRange(0, 0);
  row.hidden = true;
  resumeWorkspaceRow(list, true);
  expect(document.activeElement).toBe(pane);
  row.hidden = false;
  resumeWorkspaceRow(list);
  expect(document.activeElement).toBe(row);
  expect([
    row.selectionStart,
    row.selectionEnd,
    row.selectionDirection,
  ]).toEqual([1, 4, "backward"]);
  rememberWorkspaceRow(pane, row);
  const other = document.body.appendChild(document.createElement("button"));
  other.focus();
  resumeWorkspaceRow(list);
  expect(document.activeElement).toBe(other);
  pane.focus();
  resumeWorkspaceRow(list);
  expect(document.activeElement).toBe(pane);
});
it("rejects a clipped row and records the visible reading anchor relative to its pane", () => {
  const { pane, row, list } = workspace();
  row.getBoundingClientRect = () => new DOMRect(12, 130, 50, 30);
  expect(visibleInPane(row, pane)).toBe(false);
  row.getBoundingClientRect = () => new DOMRect(12, 14, 50, 30);
  row.dataset.readingRow = "anchor";
  list.style.overflow = "hidden";
  expect(visibleInPane(row, pane)).toBe(true);
  pane.scrollTop = 88;
  document.elementFromPoint = () => row;
  expect(workspacePosition(pane)).toEqual({ top: 88, id: "anchor", delta: 4 });
});
