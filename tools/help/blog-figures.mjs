// Diagrams are compiled from the article itself. Only validated numbers are
// interpolated into styles. Labels are plain text, including those in captions.
import { escapeHtml as escape } from "./render.mjs";

function check(condition) {
  if (!condition) throw Error("Invalid blog figure");
}

function sequence(rows) {
  const actors = rows.shift();
  check(actors?.length === 3 && rows.length > 0);
  const labels = actors.map((a) => `<b>${escape(a)}</b>`).join("");
  const events = rows
    .map((row, i) => {
      const [path, text] = row;
      check(row.length === 2);
      if (path === "---")
        return `<div class="pause" style="grid-row:${i + 1}">${escape(text)}</div>`;
      check(/^[123] > [123]$/.test(path));
      const [from, to] = path.split(" > ").map(Number);
      check(from !== to);
      return `<div class="signal ${from > to ? "back" : ""}" style="grid-row:${i + 1};grid-column:${Math.min(from, to)} / ${Math.max(from, to)}"><span>${escape(text)}</span></div>`;
    })
    .join("");
  return `<div class="actors">${labels}</div><div class="exchange">${events}</div>`;
}

function windowChart(rows) {
  const axis = rows.shift();
  check(axis?.length === 4 && rows.length > 0);
  const times = axis.map((v) => {
    check(/^([01]\d|2[0-3]):[0-5]\d$/.test(v));
    const [h, m] = v.split(":").map(Number);
    return h * 60 + m;
  });
  const duration = times.at(-1) - times[0];
  check(
    duration > 0 && times.every((t, i) => t - times[0] === (i * duration) / 3),
  );
  const intervals = rows
    .map((row) => {
      const [label, start, end] = row;
      check(
        row.length === 3 &&
          /^\d+$/.test(start) &&
          /^\d+$/.test(end) &&
          +start < +end &&
          +end <= duration,
      );
      return `<div class="interval"><b>${escape(label)}</b><div><i style="margin-left:${(100 * start) / duration}%;width:${(100 * (end - start)) / duration}%"></i></div></div>`;
    })
    .join("");
  return `<div class="axis">${axis.map((v) => `<span>${v}</span>`).join("")}</div>${intervals}`;
}

function pieces(rows) {
  const count = rows[0]?.[1]?.length;
  check(count > 0 && count <= 24);
  const grid = rows
    .map((row) => {
      const [label, bits] = row;
      check(row.length === 2 && bits.length === count && /^[01]+$/.test(bits));
      return `<div class="strip"><b>${escape(label)}</b>${[...bits].map((bit) => `<i class="${bit === "1" ? "full" : "empty"}"></i>`).join("")}</div>`;
    })
    .join("");
  return `<div class="tiles">${grid}<small>Filled squares show available pieces, from left to right.</small></div>`;
}

function bars(rows) {
  const values = rows.map((row) => {
    check(
      row.length === 2 &&
        /^\d+(\.\d+)?$/.test(row[1]) &&
        Number.isFinite(+row[1]),
    );
    return +row[1];
  });
  const max = Math.max(...values);
  check(max > 0);
  return rows
    .map(
      ([label, value]) =>
        `<div class="bar"><b>${escape(label)}</b><span>${value} s</span><div><i style="width:${100 * (value / max)}%"></i></div></div>`,
    )
    .join("");
}

const figures = new Map([
  ["sequence", sequence],
  ["window", windowChart],
  ["pieces", pieces],
  ["bars", bars],
]);
export function renderFigure(block) {
  const [fence, title, ...lines] = block.split("\n").slice(0, -1);
  const render = figures.get(fence.slice(3));
  if (!render) return null;
  const rows = lines.map((line) => line.split("|").map((s) => s.trim()));
  check(
    title?.trim() && rows.length && rows.every((row) => row.every(Boolean)),
  );
  const graphic = render(rows);
  const legend = {
    sequence:
      "Participants are numbered 1 to 3 from left to right. > indicates the direction of a message.",
    window: "Start and end are minutes from the first time shown.",
    pieces: "1 means available and 0 means missing, in piece order.",
    bars: "Times in seconds.",
  }[fence.slice(3)];
  return `<figure class="plate"><figcaption>${escape(title)}</figcaption><div aria-hidden="true">${graphic}</div><details><summary>View diagram data</summary><p>${escape(legend)}</p><pre>${escape(lines.join("\n"))}</pre></details></figure>`;
}
