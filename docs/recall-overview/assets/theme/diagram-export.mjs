export const SVG_NS = "http://www.w3.org/2000/svg";
export const SVG_MIME = "image/svg+xml;charset=utf-8";

const zhDefaults = {
  closeDialog: "\u5173\u95ed Esc",
  copiedForAI: "\u5df2\u590d\u5236",
  copyFailed: "\u590d\u5236\u5931\u8d25",
  copyForAI: "\u590d\u5236\u7ed9 AI",
  diagramActions: "\u56fe\u8868\u64cd\u4f5c",
  downloadFailed: "\u5bfc\u51fa\u5931\u8d25",
  downloadPNG: "\u4e0b\u8f7d PNG",
  downloadSVG: "\u4e0b\u8f7d SVG",
  openRawSvg: "\u65b0\u6807\u7b7e\u6253\u5f00 SVG \u2197",
  zoomDiagram: "\u653e\u5927\u67e5\u770b",
  zoomDialogLabel: "\u67b6\u6784\u56fe\u653e\u5927\u9884\u89c8",
};

const enDefaults = {
  closeDialog: "Close Esc",
  copiedForAI: "Copied!",
  copyFailed: "Copy failed",
  copyForAI: "Copy for AI",
  diagramActions: "Diagram actions",
  downloadFailed: "Export failed",
  downloadPNG: "Download PNG",
  downloadSVG: "Download SVG",
  openRawSvg: "Open SVG \u2197",
  zoomDiagram: "Zoom",
  zoomDialogLabel: "Diagram zoom preview",
};

export const createDiagramLabels = (root) => {
  const isZh = () => (root.lang || "").toLowerCase().startsWith("zh");
  return (key) => {
    let custom = {};
    try {
      custom = JSON.parse(root.dataset.deckLabels || "{}");
    } catch {}
    return custom[key] || (isZh() ? zhDefaults : enDefaults)[key] || key;
  };
};

export const collapse = (text) => (text || "").replace(/\s+/g, " ").trim();
const dedupe = (items) => [...new Set(items.filter(Boolean))];
export const stripQuery = (src) => (src || "").split("#")[0].split("?")[0];
export const isSvgPath = (src) => /\.svg$/i.test(stripQuery(src));
export const basename = (src) => (stripQuery(src).split("/").pop() || "").replace(/\.svg$/i, "").trim();
export const isVisible = (el) => !el.hidden && getComputedStyle(el).display !== "none";
export const isSameOrigin = (raw) => {
  try {
    return new URL(raw, window.location.href).origin === window.location.origin;
  } catch {
    return false;
  }
};

const parsePx = (raw) => {
  const m = String(raw || "").match(/^\s*(\d+(?:\.\d+)?)\s*(?:px)?\s*$/i);
  const v = m ? Number.parseFloat(m[1]) : Number.NaN;
  return Number.isFinite(v) && v > 0 ? v : Number.NaN;
};

const collectText = (node, chunks) => {
  for (const child of node.childNodes) {
    if (child.nodeType === 3) {
      const part = collapse(child.nodeValue);
      if (part) chunks.push(part);
    } else if (child.nodeType === 1) {
      collectText(child, chunks);
    }
  }
};

export const svgToMarkdown = (svgRoot, fallbackTitle) => {
  const viewBox = collapse(svgRoot.getAttribute("viewBox"));
  let title = "";
  let desc = "";
  const nodes = [];
  const edges = [];
  const groups = [];
  const loose = [];

  const appendLabel = (raw, nIdx, eIdx, gIdx) => {
    const clean = collapse(raw);
    if (!clean) return;
    if (nIdx >= 0) {
      if (!nodes[nIdx].label) nodes[nIdx].label = clean;
      else if (!nodes[nIdx].label.includes(clean)) nodes[nIdx].label += " \u2014 " + clean;
      return;
    }
    if (eIdx >= 0) {
      if (!edges[eIdx].label) edges[eIdx].label = clean;
      else if (!edges[eIdx].label.includes(clean)) edges[eIdx].label += " " + clean;
      return;
    }
    if (gIdx >= 0) {
      groups[gIdx].labels.push(clean);
      return;
    }
    loose.push(clean);
  };

  const walk = (el, nIdx, eIdx, gIdx) => {
    const tag = (el.localName || el.tagName || "").toLowerCase();
    if (tag === "defs" || tag === "style" || tag === "script") return;
    if (tag === "title") {
      if (!title) title = collapse(el.textContent);
      return;
    }
    if (tag === "desc") {
      if (!desc) desc = collapse(el.textContent);
      return;
    }
    let nextN = nIdx;
    let nextE = eIdx;
    let nextG = gIdx;
    const nodeId = collapse(el.getAttribute("data-bp-node"));
    if (nodeId) {
      nodes.push({ id: nodeId, label: collapse(el.getAttribute("data-bp-label")) });
      nextN = nodes.length - 1;
    }
    const fromAttr = collapse(el.getAttribute("data-bp-from"));
    const toAttr = collapse(el.getAttribute("data-bp-to"));
    if (el.hasAttribute("data-bp-edge") || (fromAttr && toAttr)) {
      let from = fromAttr;
      let to = toAttr;
      if (!from && !to) {
        const parts = (el.getAttribute("data-bp-edge") || "").split("->");
        if (parts.length >= 2) {
          from = collapse(parts[0]);
          to = collapse(parts.slice(1).join("->"));
        }
      }
      if (from && to) {
        edges.push({ from, to, label: collapse(el.getAttribute("data-bp-label")) });
        nextE = edges.length - 1;
      }
    }
    if (tag === "g" && !nodeId && !fromAttr) {
      const gName = collapse(el.getAttribute("aria-label") || el.getAttribute("id"));
      if (gName) {
        groups.push({ name: gName, labels: [] });
        nextG = groups.length - 1;
      }
    }
    if (tag === "text") {
      const chunks = [];
      collectText(el, chunks);
      appendLabel(chunks.join(" "), nextN, nextE, nextG);
      return;
    }
    for (const child of el.children) walk(child, nextN, nextE, nextG);
  };

  for (const child of svgRoot.children) walk(child, -1, -1, -1);

  const lines = [`# ${title || collapse(fallbackTitle) || "SVG Diagram"}`, ""];
  lines.push(viewBox ? `> Blueprint SVG diagram (\`viewBox: ${viewBox}\`)` : "> Blueprint SVG diagram");
  if (desc) lines.push(`> ${desc}`);
  if (nodes.length) {
    lines.push("", "## Nodes", "");
    for (const n of nodes) lines.push(n.label ? `- \`${n.id}\`: ${n.label}` : `- \`${n.id}\``);
  }
  if (edges.length) {
    lines.push("", "## Connections", "");
    for (const e of edges) lines.push(e.label ? `- \`${e.from}\` -> \`${e.to}\`: ${e.label}` : `- \`${e.from}\` -> \`${e.to}\``);
  }
  const cleanGroups = groups.map((g) => ({ name: g.name, labels: dedupe(g.labels) })).filter((g) => g.labels.length);
  const cleanLoose = dedupe(loose);
  if (cleanGroups.length || cleanLoose.length) {
    lines.push("", "## Labels", "");
    for (const g of cleanGroups) lines.push(`- **${g.name}**: ${g.labels.join(" \u00b7 ")}`);
    for (const item of cleanLoose) lines.push(`- ${item}`);
  }
  return lines.join("\n") + "\n";
};

export const parseSvgSize = (svgEl, imgEl) => {
  const vb = (svgEl.getAttribute("viewBox") || "").trim().split(/[\s,]+/).map(Number);
  if (vb.length === 4 && vb[2] > 0 && vb[3] > 0) return { w: vb[2], h: vb[3] };
  const w = parsePx(svgEl.getAttribute("width"));
  const h = parsePx(svgEl.getAttribute("height"));
  if (Number.isFinite(w) && Number.isFinite(h)) return { w, h };
  if (imgEl && imgEl.naturalWidth > 0 && imgEl.naturalHeight > 0) return { w: imgEl.naturalWidth, h: imgEl.naturalHeight };
  return { w: 1200, h: 800 };
};

export const detectBackdropMode = (svgEl, w, h) => {
  const skip = new Set(["defs", "title", "desc", "style", "metadata"]);
  for (const child of svgEl.children) {
    const tag = (child.localName || child.tagName || "").toLowerCase();
    if (skip.has(tag)) continue;
    if (tag !== "rect") return "none";
    const rw = parsePx(child.getAttribute("width"));
    const rh = parsePx(child.getAttribute("height"));
    const rawW = (child.getAttribute("width") || "").trim();
    const rawH = (child.getAttribute("height") || "").trim();
    const fullW = rawW === "100%" || (Number.isFinite(rw) && rw >= w * 0.95);
    const fullH = rawH === "100%" || (Number.isFinite(rh) && rh >= h * 0.95);
    if (!fullW || !fullH) return "none";
    const rx = parsePx(child.getAttribute("rx")) || 0;
    const ry = parsePx(child.getAttribute("ry")) || 0;
    return rx > 0 || ry > 0 ? "rounded" : "solid";
  }
  return "none";
};

export const renderPng = (svgEl, w, h, fallbackBg) => {
  const scale = Math.min(2, 4096 / Math.max(w, h, 1));
  const cw = Math.max(1, Math.round(w * scale));
  const ch = Math.max(1, Math.round(h * scale));
  const backdropMode = detectBackdropMode(svgEl, w, h);
  const clone = svgEl.cloneNode(true);
  clone.setAttribute("xmlns", SVG_NS);
  if (!clone.getAttribute("viewBox")) clone.setAttribute("viewBox", `0 0 ${w} ${h}`);
  clone.setAttribute("width", String(cw));
  clone.setAttribute("height", String(ch));
  const blobUrl = URL.createObjectURL(new Blob([new XMLSerializer().serializeToString(clone)], { type: SVG_MIME }));
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => {
      try {
        const canvas = document.createElement("canvas");
        canvas.width = cw;
        canvas.height = ch;
        const ctx = canvas.getContext("2d");
        if (!ctx) throw new Error("no canvas context");
        if (backdropMode === "none") {
          ctx.fillStyle = fallbackBg || "#ffffff";
          ctx.fillRect(0, 0, cw, ch);
        } else {
          ctx.clearRect(0, 0, cw, ch);
        }
        ctx.drawImage(image, 0, 0, cw, ch);
        URL.revokeObjectURL(blobUrl);
        canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error("empty png"))), "image/png");
      } catch (err) {
        URL.revokeObjectURL(blobUrl);
        reject(err);
      }
    };
    image.onerror = () => {
      URL.revokeObjectURL(blobUrl);
      reject(new Error("image load failed"));
    };
    image.src = blobUrl;
  });
};

export const saveBlob = (blob, filename) => {
  const link = document.createElement("a");
  const url = URL.createObjectURL(blob);
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
};

export const writeClipboard = async (text) => {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {}
  }
  const prev = document.activeElement;
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.style.cssText = "position:fixed;left:-9999px;top:0;opacity:0";
  document.body.appendChild(ta);
  ta.focus({ preventScroll: true });
  ta.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {}
  ta.remove();
  if (prev instanceof HTMLElement) prev.focus({ preventScroll: true });
  return ok;
};

export const makeIcon = (kind) => {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "diagram-action-icon");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.65");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  const add = (tag, attrs) => {
    const node = document.createElementNS(SVG_NS, tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    svg.appendChild(node);
  };
  if (kind === "zoom") {
    add("circle", { cx: "7", cy: "7", r: "4.5" });
    add("path", { d: "M10.5 10.5L14 14M7 5v4M5 7h4" });
  } else if (kind === "copy") {
    add("rect", { x: "5.5", y: "5.5", width: "8", height: "8", rx: "1.5" });
    add("path", { d: "M10.5 5.5V3.75A1.25 1.25 0 0 0 9.25 2.5h-5.5A1.25 1.25 0 0 0 2.5 3.75v5.5a1.25 1.25 0 0 0 1.25 1.25H5.5" });
  } else if (kind === "svg") {
    add("path", { d: "M8 2.5v7.5m0 0-3-3m3 3 3-3M2.75 11.5v1.25a1.25 1.25 0 0 0 1.25 1.25h8a1.25 1.25 0 0 0 1.25-1.25V11.5" });
  } else {
    add("rect", { x: "2.25", y: "2.75", width: "11.5", height: "10.5", rx: "1.5" });
    add("circle", { cx: "5.75", cy: "6.25", r: "1" });
    add("path", { d: "m13.75 10.5-3.25-2.75-4.25 4.25" });
  }
  return svg;
};
