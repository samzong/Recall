(() => {
  const root = document.documentElement;
  if (root.dataset.bpDiagramActionsReady === "1") return;
  root.dataset.bpDiagramActionsReady = "1";

  const SVG_NS = "http://www.w3.org/2000/svg";
  const SVG_MIME = "image/svg+xml;charset=utf-8";
  const isZh = () => (root.lang || "").toLowerCase().startsWith("zh");
  const zhDefaults = {
    copiedForAI: "\u5df2\u590d\u5236",
    copyFailed: "\u590d\u5236\u5931\u8d25",
    copyForAI: "\u590d\u5236\u7ed9 AI",
    diagramActions: "\u56fe\u8868\u64cd\u4f5c",
    downloadFailed: "\u5bfc\u51fa\u5931\u8d25",
    downloadPNG: "\u4e0b\u8f7d PNG",
    downloadSVG: "\u4e0b\u8f7d SVG",
  };
  const enDefaults = {
    copiedForAI: "Copied!",
    copyFailed: "Copy failed",
    copyForAI: "Copy for AI",
    diagramActions: "Diagram actions",
    downloadFailed: "Export failed",
    downloadPNG: "Download PNG",
    downloadSVG: "Download SVG",
  };
  const label = (key) => {
    let custom = {};
    try {
      custom = JSON.parse(root.dataset.deckLabels || "{}");
    } catch {}
    return custom[key] || (isZh() ? zhDefaults : enDefaults)[key] || key;
  };
  const collapse = (text) => (text || "").replace(/\s+/g, " ").trim();
  const dedupe = (items) => [...new Set(items.filter(Boolean))];
  const stripQuery = (src) => (src || "").split("#")[0].split("?")[0];
  const isSvgPath = (src) => /\.svg$/i.test(stripQuery(src));
  const basename = (src) => (stripQuery(src).split("/").pop() || "").replace(/\.svg$/i, "").trim();
  const isVisible = (el) => !el.hidden && getComputedStyle(el).display !== "none";
  const isSameOrigin = (raw) => {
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

  const svgToMarkdown = (svgRoot, fallbackTitle) => {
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

  const parseSvgSize = (svgEl, imgEl) => {
    const vb = (svgEl.getAttribute("viewBox") || "").trim().split(/[\s,]+/).map(Number);
    if (vb.length === 4 && vb[2] > 0 && vb[3] > 0) return { w: vb[2], h: vb[3] };
    const w = parsePx(svgEl.getAttribute("width"));
    const h = parsePx(svgEl.getAttribute("height"));
    if (Number.isFinite(w) && Number.isFinite(h)) return { w, h };
    if (imgEl && imgEl.naturalWidth > 0 && imgEl.naturalHeight > 0) return { w: imgEl.naturalWidth, h: imgEl.naturalHeight };
    return { w: 1200, h: 800 };
  };

  const saveBlob = (blob, filename) => {
    const link = document.createElement("a");
    const url = URL.createObjectURL(blob);
    link.href = url;
    link.download = filename;
    document.body.appendChild(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  const writeClipboard = async (text) => {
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

  const makeIcon = (kind) => {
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
    if (kind === "copy") {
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

  const toolbars = [];
  const syncLabels = () => {
    for (const entry of toolbars) {
      entry.toolbar.setAttribute("aria-label", label("diagramActions"));
      for (const item of entry.buttons) {
        if (!item.btn.dataset.state) item.labelEl.textContent = label(item.labelKey);
      }
    }
  };

  const flashButton = (btn, labelEl, state, text, resetKey) => {
    if (btn._bpTimer) clearTimeout(btn._bpTimer);
    btn.dataset.state = state;
    labelEl.textContent = text;
    btn._bpTimer = setTimeout(() => {
      delete btn.dataset.state;
      labelEl.textContent = label(resetKey);
      btn._bpTimer = 0;
    }, 1500);
  };

  const listMedia = (container, directOnly) => {
    const svgs = [...container.querySelectorAll(directOnly ? ":scope > svg" : "svg")].filter(
      (el) => !el.classList.contains("diagram-action-icon")
    );
    const imgs = [...container.querySelectorAll(directOnly ? ":scope > img" : "img")].filter(
      (el) => isSvgPath(el.getAttribute("src") || "") || isSvgPath(el.currentSrc || "")
    );
    return { svgs, imgs };
  };

  const pickMedia = (container, directOnly) => {
    const { svgs, imgs } = listMedia(container, directOnly);
    const visSvg = svgs.find(isVisible);
    if (visSvg) return { inlineSvg: visSvg, imgEl: null };
    const visImg = imgs.find(isVisible);
    if (visImg) return { inlineSvg: null, imgEl: visImg };
    if (svgs.length) return { inlineSvg: svgs[0], imgEl: null };
    if (imgs.length) return { inlineSvg: null, imgEl: imgs[0] };
    return { inlineSvg: null, imgEl: null };
  };

  const resolveSource = async (shell, mediaRoot, directOnly) => {
    const { inlineSvg, imgEl } = pickMedia(mediaRoot, directOnly);
    const sectionId = shell.closest("section[id]")?.id || "";
    if (inlineSvg) {
      const clone = inlineSvg.cloneNode(true);
      if (!clone.getAttribute("xmlns")) clone.setAttribute("xmlns", SVG_NS);
      const baseName = (shell.dataset.diagramName || inlineSvg.id || sectionId || "diagram").replace(/\.svg$/i, "");
      return {
        svgEl: clone,
        xml: new XMLSerializer().serializeToString(clone),
        baseName,
        fallbackTitle: inlineSvg.getAttribute("aria-label") || mediaRoot.getAttribute("aria-label") || baseName,
        imgEl: null,
      };
    }
    if (!imgEl) return null;
    const rawSrc = imgEl.getAttribute("src") || imgEl.currentSrc || "";
    if (!isSvgPath(rawSrc) && !isSvgPath(imgEl.currentSrc || "")) return null;
    const fetchUrl = imgEl.currentSrc || rawSrc;
    const baseName = (shell.dataset.diagramName || basename(rawSrc) || basename(fetchUrl) || sectionId || "diagram").replace(/\.svg$/i, "");
    const res = await fetch(fetchUrl);
    if (!res.ok) {
      const err = new Error(`HTTP ${res.status}`);
      err.bpKind = "http";
      throw err;
    }
    const xml = await res.text();
    const parsed = new DOMParser().parseFromString(xml, "image/svg+xml");
    const svgEl = parsed.documentElement;
    if (!svgEl || (svgEl.localName || "").toLowerCase() !== "svg" || parsed.querySelector("parsererror")) {
      const err = new Error("invalid svg");
      err.bpKind = "invalid";
      throw err;
    }
    if (!svgEl.getAttribute("xmlns")) svgEl.setAttribute("xmlns", SVG_NS);
    return {
      svgEl,
      xml,
      baseName,
      fallbackTitle: imgEl.getAttribute("alt") || mediaRoot.getAttribute("aria-label") || baseName,
      imgEl,
    };
  };

  const renderPng = (svgEl, w, h) => {
    const scale = Math.min(2, 4096 / Math.max(w, h, 1));
    const cw = Math.max(1, Math.round(w * scale));
    const ch = Math.max(1, Math.round(h * scale));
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
          ctx.fillStyle = "#ffffff";
          ctx.fillRect(0, 0, cw, ch);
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

  const init = () => {
    if (root.dataset.diagramActions === "off") return;
    for (const shell of document.querySelectorAll(".diagram-shell")) {
      if (shell.dataset.diagramActions === "off" || shell.querySelector(".diagram-actions")) continue;
      const scrollEl = shell.querySelector(".diagram-scroll");
      const directOnly = !scrollEl;
      const initial = listMedia(scrollEl || shell, directOnly);
      if (!initial.svgs.length && !initial.imgs.length) continue;

      let stage;
      let insertBeforeNode;
      if (scrollEl) {
        stage = scrollEl.parentElement?.classList.contains("diagram-stage") ? scrollEl.parentElement : null;
        if (!stage) {
          stage = document.createElement("div");
          stage.className = "diagram-stage";
          scrollEl.parentNode.insertBefore(stage, scrollEl);
          stage.appendChild(scrollEl);
        }
        insertBeforeNode = scrollEl;
      } else {
        const mediaNodes = [...initial.svgs, ...initial.imgs];
        const first = mediaNodes[0];
        stage = first.parentElement?.classList.contains("diagram-stage") ? first.parentElement : null;
        if (!stage) {
          stage = document.createElement("div");
          stage.className = "diagram-stage";
          first.parentNode.insertBefore(stage, first);
          for (const node of mediaNodes) stage.appendChild(node);
        }
        insertBeforeNode = stage.firstChild;
      }
      const queryRoot = scrollEl || stage;

      const toolbar = document.createElement("div");
      toolbar.className = "diagram-actions";
      toolbar.setAttribute("role", "toolbar");
      toolbar.setAttribute("aria-label", label("diagramActions"));

      const specs = [
        { action: "copy", labelKey: "copyForAI" },
        { action: "svg", labelKey: "downloadSVG" },
        { action: "png", labelKey: "downloadPNG" },
      ];
      const buttons = [];

      for (const spec of specs) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "diagram-action-btn";
        btn.dataset.diagramAction = spec.action;
        const labelEl = document.createElement("span");
        labelEl.className = "diagram-action-label";
        labelEl.textContent = label(spec.labelKey);
        btn.append(makeIcon(spec.action), labelEl);
        toolbar.appendChild(btn);
        buttons.push({ btn, labelEl, labelKey: spec.labelKey });

        if (spec.action === "copy") {
          btn.addEventListener("click", async () => {
            try {
              let md = (shell.dataset.diagramLlms || "").trim();
              if (!md) {
                const src = await resolveSource(shell, queryRoot, directOnly);
                if (!src) throw new Error("missing svg");
                md = svgToMarkdown(src.svgEl, src.fallbackTitle);
              }
              const ok = await writeClipboard(md);
              flashButton(btn, labelEl, ok ? "copied" : "error", label(ok ? "copiedForAI" : "copyFailed"), "copyForAI");
            } catch {
              flashButton(btn, labelEl, "error", label("copyFailed"), "copyForAI");
            }
          });
        } else if (spec.action === "svg") {
          btn.addEventListener("click", async () => {
            try {
              const src = await resolveSource(shell, queryRoot, directOnly);
              if (!src) throw new Error("missing svg");
              saveBlob(new Blob([src.xml], { type: SVG_MIME }), `${src.baseName}.svg`);
            } catch (err) {
              const fallbackImg = pickMedia(queryRoot, directOnly).imgEl;
              const rawSrc = fallbackImg ? fallbackImg.getAttribute("src") || fallbackImg.currentSrc || "" : "";
              const canFallback =
                err?.bpKind !== "http" &&
                err?.bpKind !== "invalid" &&
                rawSrc &&
                isSvgPath(rawSrc) &&
                (window.location.protocol === "file:" || isSameOrigin(rawSrc));
              if (canFallback) {
                const name = (shell.dataset.diagramName || basename(rawSrc) || "diagram").replace(/\.svg$/i, "");
                const link = document.createElement("a");
                link.href = rawSrc;
                link.download = `${name}.svg`;
                document.body.appendChild(link);
                link.click();
                link.remove();
              } else {
                flashButton(btn, labelEl, "error", label("downloadFailed"), "downloadSVG");
              }
            }
          });
        } else {
          btn.addEventListener("click", async () => {
            try {
              const src = await resolveSource(shell, queryRoot, directOnly);
              if (!src) throw new Error("missing svg");
              const { w, h } = parseSvgSize(src.svgEl, src.imgEl);
              const blob = await renderPng(src.svgEl, w, h);
              saveBlob(blob, `${src.baseName}.png`);
            } catch {
              flashButton(btn, labelEl, "error", label("downloadFailed"), "downloadPNG");
            }
          });
        }
      }

      stage.insertBefore(toolbar, insertBeforeNode);
      toolbars.push({ toolbar, buttons });
    }

    if (toolbars.length) {
      if (typeof MutationObserver === "function") {
        const observer = new MutationObserver(syncLabels);
        observer.observe(root, { attributes: true, attributeFilter: ["lang", "data-deck-labels"] });
      }
      document.addEventListener("blueprint:deck-refresh", syncLabels);
    }
  };

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init, { once: true });
  else init();
})();
