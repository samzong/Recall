(() => {
  const root = document.documentElement;
  if (root.dataset.bpDiagramActionsReady === "1") return;
  root.dataset.bpDiagramActionsReady = "1";

  const scriptSrc =
    document.currentScript?.src ||
    document.querySelector('script[src*="diagram-actions.js"]')?.src ||
    "";

  const init = async () => {
    if (root.dataset.diagramActions === "off") return;
    const {
      SVG_NS,
      SVG_MIME,
      createDiagramLabels,
      collapse,
      isSvgPath,
      basename,
      isVisible,
      isSameOrigin,
      svgToMarkdown,
      parseSvgSize,
      renderPng,
      saveBlob,
      writeClipboard,
      makeIcon,
    } = await import(new URL("./diagram-export.mjs", scriptSrc || window.location.href).href);

    const label = createDiagramLabels(root);

    let lightbox = null;
    let lightboxTitle = null;
    let lightboxRaw = null;
    let lightboxClose = null;
    let lightboxImg = null;
    let activeZoomCtx = null;
    let activeBlobUrl = "";

    const clearBlobUrl = () => {
      if (activeBlobUrl) {
        URL.revokeObjectURL(activeBlobUrl);
        activeBlobUrl = "";
      }
    };

    const ensureLightbox = () => {
      if (lightbox) return lightbox;
      if (document.getElementById("diagram-lightbox")) return null;
      lightbox = document.createElement("dialog");
      lightbox.className = "bp-deck-dialog bp-lightbox-dialog";
      lightbox.setAttribute("aria-label", label("zoomDialogLabel"));

      const head = document.createElement("div");
      head.className = "bp-dialog-head";
      lightboxTitle = document.createElement("strong");
      lightboxTitle.className = "bp-dialog-title";
      const actions = document.createElement("div");
      actions.className = "bp-dialog-actions";
      lightboxRaw = document.createElement("a");
      lightboxRaw.className = "bp-dialog-link";
      lightboxRaw.target = "_blank";
      lightboxRaw.rel = "noopener noreferrer";
      lightboxClose = document.createElement("button");
      lightboxClose.type = "button";
      lightboxClose.className = "bp-dialog-btn";
      lightboxClose.addEventListener("click", () => lightbox.close());
      actions.append(lightboxRaw, lightboxClose);
      head.append(lightboxTitle, actions);

      const body = document.createElement("div");
      body.className = "bp-lightbox-body";
      lightboxImg = document.createElement("img");
      lightboxImg.alt = "";
      body.appendChild(lightboxImg);

      lightbox.append(head, body);
      lightbox.addEventListener("click", (event) => {
        if (event.target === lightbox) lightbox.close();
      });
      lightbox.addEventListener("close", () => {
        clearBlobUrl();
        if (lightboxImg) lightboxImg.removeAttribute("src");
        activeZoomCtx = null;
      });
      document.body.appendChild(lightbox);
      return lightbox;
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

    const syncLightboxView = () => {
      if (!lightbox || !lightbox.open || !activeZoomCtx) return;
      const { shell, queryRoot, directOnly } = activeZoomCtx;
      const { inlineSvg, imgEl } = pickMedia(queryRoot, directOnly);
      const sec = shell.closest("section");
      const heading = sec ? sec.querySelector("h2, h1") : null;
      lightbox.setAttribute("aria-label", label("zoomDialogLabel"));
      if (lightboxRaw) lightboxRaw.textContent = label("openRawSvg");
      if (lightboxClose) {
        lightboxClose.textContent = label("closeDialog");
        lightboxClose.setAttribute("aria-label", label("closeDialog"));
      }
      lightbox.classList.toggle("is-dark-diagram", shell.classList.contains("is-dark-frame"));

      clearBlobUrl();
      if (imgEl) {
        const src = imgEl.getAttribute("src") || imgEl.currentSrc || "";
        const alt = imgEl.getAttribute("alt") || "";
        const title = (heading && collapse(heading.textContent)) || alt.split("\uff1a")[0].trim() || label("zoomDialogLabel");
        if (lightboxTitle) lightboxTitle.textContent = title;
        if (lightboxImg) {
          lightboxImg.setAttribute("src", src);
          lightboxImg.setAttribute("alt", alt);
        }
        if (lightboxRaw) {
          lightboxRaw.hidden = !src;
          if (src) lightboxRaw.setAttribute("href", src);
        }
        return;
      }
      if (inlineSvg) {
        const clone = inlineSvg.cloneNode(true);
        if (!clone.getAttribute("xmlns")) clone.setAttribute("xmlns", SVG_NS);
        activeBlobUrl = URL.createObjectURL(new Blob([new XMLSerializer().serializeToString(clone)], { type: SVG_MIME }));
        const title = (heading && collapse(heading.textContent)) || inlineSvg.getAttribute("aria-label") || label("zoomDialogLabel");
        if (lightboxTitle) lightboxTitle.textContent = title;
        if (lightboxImg) {
          lightboxImg.setAttribute("src", activeBlobUrl);
          lightboxImg.setAttribute("alt", title);
        }
        if (lightboxRaw) lightboxRaw.hidden = true;
      }
    };

    const openZoom = (shell, queryRoot, directOnly) => {
      const dlg = ensureLightbox();
      if (!dlg) return;
      activeZoomCtx = { shell, queryRoot, directOnly };
      if (!dlg.open) dlg.showModal();
      syncLightboxView();
    };

    const toolbars = [];
    const syncLabels = () => {
      for (const entry of toolbars) {
        entry.toolbar.setAttribute("aria-label", label("diagramActions"));
        for (const item of entry.buttons) {
          if (!item.btn.dataset.state) item.labelEl.textContent = label(item.labelKey);
        }
      }
      syncLightboxView();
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

    const zoomEnabledGlobal = root.dataset.diagramZoom !== "off" && !document.getElementById("diagram-lightbox");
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
      const zoomEnabled = zoomEnabledGlobal && shell.dataset.diagramZoom !== "off";

      if (zoomEnabled) {
        for (const media of [...initial.imgs, ...initial.svgs]) {
          if (media.closest("a[href]")) continue;
          media.classList.add("is-zoomable");
          media.addEventListener("click", () => openZoom(shell, queryRoot, directOnly));
        }
        const captionLink = shell.querySelector('.diagram-caption a[href*=".svg"][data-diagram-zoom="on"]');
        if (captionLink) {
          captionLink.addEventListener("click", (event) => {
            if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
            event.preventDefault();
            openZoom(shell, queryRoot, directOnly);
          });
        }
      }

      const toolbar = document.createElement("div");
      toolbar.className = "diagram-actions";
      toolbar.setAttribute("role", "toolbar");
      toolbar.setAttribute("aria-label", label("diagramActions"));

      const specs = zoomEnabled
        ? [
            { action: "zoom", labelKey: "zoomDiagram" },
            { action: "copy", labelKey: "copyForAI" },
            { action: "svg", labelKey: "downloadSVG" },
            { action: "png", labelKey: "downloadPNG" },
          ]
        : [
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

        if (spec.action === "zoom") {
          btn.addEventListener("click", () => openZoom(shell, queryRoot, directOnly));
        } else if (spec.action === "copy") {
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
              const bg = shell.classList.contains("is-dark-frame")
                ? getComputedStyle(scrollEl || shell).backgroundColor || "#0b1017"
                : "#ffffff";
              const blob = await renderPng(src.svgEl, w, h, bg);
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
