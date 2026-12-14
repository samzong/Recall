export const createDeckControls = (root) => {
  const isZh = () => (root.lang || "").toLowerCase().startsWith("zh");
  const zhNums = ["\u96f6", "\u4e00", "\u4e8c", "\u4e09", "\u56db", "\u4e94", "\u516d", "\u4e03", "\u516b", "\u4e5d"];
  const romanMap = { I: 1, II: 2, III: 3, IV: 4, V: 5, VI: 6, VII: 7, VIII: 8, IX: 9 };
  const zhDefaults = {
    backToTop: "\u56de\u5230\u9876\u90e8",
    chapterOverview: "\u7ae0\u8282\u5feb\u901f\u5bfc\u89c8",
    closeDialog: "\u5173\u95ed Esc",
    downloadPdf: "\u4e0b\u8f7d PDF",
    exitFullscreen: "\u9000\u51fa\u5168\u5c4f",
    fullscreen: "\u5168\u5c4f",
    mobileSectionNavigation: "\u79fb\u52a8\u7aef\u7ae0\u8282\u5bfc\u822a",
    next: "\u4e0b\u4e00\u7ae0",
    openOverview: "\u6253\u5f00\u7ae0\u8282\u603b\u89c8 (G)",
    overviewHint: "\u6309 1\u20139 \u8df3\u5e55 \u00b7 \u70b9\u51fb\u7ae0\u8282\u76f4\u8fbe \u00b7 Esc \u5173\u95ed",
    overviewHintNoActs: "\u70b9\u51fb\u7ae0\u8282\u76f4\u8fbe \u00b7 Esc \u5173\u95ed",
    printPdf: "\u5bfc\u51fa PDF",
    sectionNavigation: "\u7ae0\u8282\u5bfc\u822a",
    separator: "\uff1a",
    switchLang: "Switch to English",
  };
  const enDefaults = {
    backToTop: "Back to top",
    chapterOverview: "Chapter overview",
    closeDialog: "Close Esc",
    downloadPdf: "Download PDF",
    exitFullscreen: "Exit fullscreen",
    fullscreen: "Fullscreen",
    mobileSectionNavigation: "Mobile chapter navigation",
    next: "Next",
    openOverview: "Open chapter overview (G)",
    overviewHint: "Press 1-9 for acts \u00b7 Click any chapter \u00b7 Esc to close",
    overviewHintNoActs: "Click any chapter \u00b7 Esc to close",
    printPdf: "Save as PDF",
    sectionNavigation: "Chapter navigation",
    separator: ": ",
    switchLang: "\u5207\u6362\u4e3a\u4e2d\u6587",
  };

  const label = (key) => {
    let customLabels = {};
    try {
      customLabels = JSON.parse(root.dataset.deckLabels || "{}");
    } catch {}
    const defaults = isZh() ? zhDefaults : enDefaults;
    return customLabels[key] || defaults[key] || key;
  };

  const formatActBadge = (section) => {
    if (!section) return "";
    const actRoman = (section.dataset.act || "").trim();
    const actNumRaw = (section.dataset.actNum || "").trim();
    const num = Number.parseInt(actNumRaw, 10) || romanMap[actRoman.toUpperCase()] || 0;
    if (isZh()) {
      const explicitZh = (section.dataset.actBadgeZh || "").trim();
      if (explicitZh) return explicitZh;
      if (num >= 1 && num <= 9) return `\u7b2c${zhNums[num]}\u5e55`;
      if (actRoman) return `ACT ${actRoman}`;
      return "";
    }
    const explicitEn = (section.dataset.actBadge || "").trim();
    if (explicitEn) return explicitEn;
    if (actRoman) return `ACT ${actRoman}`;
    if (num >= 1) return `ACT ${num}`;
    return "";
  };

  const formatActTitle = (section) => {
    if (!section) return "";
    if (isZh()) {
      const zhTitle = (section.dataset.actTitleZh || "").trim();
      if (zhTitle) return zhTitle;
    }
    return (section.dataset.actTitle || "").trim();
  };

  const formatOverviewHint = (actNums) => {
    let customLabels = {};
    try {
      customLabels = JSON.parse(root.dataset.deckLabels || "{}");
    } catch {}
    if (customLabels.overviewHint) return customLabels.overviewHint;
    const nums = [...new Set((actNums || []).map((n) => Number.parseInt(n, 10)).filter((n) => n >= 1 && n <= 9))].sort((a, b) => a - b);
    if (nums.length < 2) return label("overviewHintNoActs");
    const min = nums[0];
    const max = nums[nums.length - 1];
    if (isZh()) {
      return `\u6309 ${min}\u2013${max} \u8df3\u5e55 \u00b7 \u70b9\u51fb\u7ae0\u8282\u76f4\u8fbe \u00b7 Esc \u5173\u95ed`;
    }
    return `Press ${min}-${max} for acts \u00b7 Click any chapter \u00b7 Esc to close`;
  };

  const resolveSafePdfHref = (raw) => {
    const trimmed = (raw || "").trim();
    if (!trimmed || trimmed.toLowerCase() === "off") return "";
    try {
      const parsed = new URL(trimmed, window.location.href);
      if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "";
      return parsed.href;
    } catch {
      return "";
    }
  };

  const triggerPdf = () => {
    if ((root.dataset.deckPdf || "").trim().toLowerCase() === "off") return;
    const href = resolveSafePdfHref(root.dataset.deckPdf || "");
    if (href) {
      const link = document.createElement("a");
      link.href = href;
      let filename = "deck.pdf";
      try {
        const seg = new URL(href).pathname.split("/").pop();
        if (seg) filename = decodeURIComponent(seg);
      } catch {}
      link.download = filename;
      link.rel = "noopener noreferrer";
      document.body.appendChild(link);
      link.click();
      link.remove();
      return;
    }
    window.print();
  };

  const makePdfIcon = () => {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.6");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    svg.innerHTML = '<path d="M8 2.5v7.5M5 7.5 8 10.5l3-3M3 13h10"/>';
    return svg;
  };

  let railLangButton = null;
  let mobileLangButton = null;
  let railPdfButton = null;
  let mobilePdfButton = null;

  const dispatchLangToggle = () => {
    document.dispatchEvent(new CustomEvent("blueprint:lang-toggle", { bubbles: true }));
  };

  const syncSlots = ({ rail, railFsButton, mobileNav, mobileNext }) => {
    const code = (root.dataset.deckLangCode || "").trim();
    const langTip = (root.dataset.deckLangLabel || "").trim() || label("switchLang");
    if (!code) {
      if (railLangButton) {
        railLangButton.remove();
        railLangButton = null;
      }
      if (mobileLangButton) {
        mobileLangButton.remove();
        mobileLangButton = null;
        if (mobileNav && !mobileNav.querySelector(".mobile-deck-lang")) {
          mobileNav.classList.remove("has-lang");
        }
      }
    } else {
      if (rail && !railLangButton && !rail.querySelector(".deck-rail-lang")) {
        railLangButton = document.createElement("button");
        railLangButton.type = "button";
        railLangButton.className = "deck-rail-lang";
        railLangButton.dataset.deckAction = "lang";
        const tip = document.createElement("span");
        tip.className = "deck-rail-tip";
        const codeEl = document.createElement("span");
        codeEl.className = "deck-rail-lang-code";
        railLangButton.append(tip, codeEl);
        railLangButton.addEventListener("click", dispatchLangToggle);
        rail.insertBefore(railLangButton, railFsButton?.parentNode === rail ? railFsButton : rail.firstChild);
      }
      if (railLangButton) {
        railLangButton.setAttribute("aria-label", langTip);
        const tip = railLangButton.querySelector(".deck-rail-tip");
        const codeEl = railLangButton.querySelector(".deck-rail-lang-code");
        if (tip) tip.textContent = langTip;
        if (codeEl) codeEl.textContent = code;
      }
      if (mobileNav && !mobileLangButton && !mobileNav.querySelector(".mobile-deck-lang")) {
        mobileLangButton = document.createElement("button");
        mobileLangButton.type = "button";
        mobileLangButton.className = "mobile-deck-lang";
        mobileLangButton.dataset.deckAction = "lang";
        mobileLangButton.addEventListener("click", dispatchLangToggle);
        mobileNav.insertBefore(mobileLangButton, mobileNext?.parentNode === mobileNav ? mobileNext : null);
        mobileNav.classList.add("has-lang");
      }
      if (mobileLangButton) {
        mobileLangButton.setAttribute("aria-label", langTip);
        mobileLangButton.textContent = code;
      }
    }

    const pdfRaw = (root.dataset.deckPdf || "").trim();
    if (pdfRaw.toLowerCase() === "off") {
      if (railPdfButton) {
        railPdfButton.remove();
        railPdfButton = null;
      }
      if (mobilePdfButton) {
        mobilePdfButton.remove();
        mobilePdfButton = null;
      }
      if (mobileNav) mobileNav.classList.remove("has-pdf");
      return;
    }

    const hasStatic = Boolean(resolveSafePdfHref(pdfRaw));
    const pdfTip = (root.dataset.deckPdfLabel || "").trim() || label(hasStatic ? "downloadPdf" : "printPdf");
    if (rail && !railPdfButton && !rail.querySelector(".deck-rail-pdf")) {
      railPdfButton = document.createElement("button");
      railPdfButton.type = "button";
      railPdfButton.className = "deck-rail-pdf";
      railPdfButton.dataset.deckAction = "pdf";
      const tip = document.createElement("span");
      tip.className = "deck-rail-tip";
      railPdfButton.append(tip, makePdfIcon());
      railPdfButton.addEventListener("click", triggerPdf);
      rail.insertBefore(railPdfButton, railFsButton?.parentNode === rail ? railFsButton : rail.firstChild);
    }
    if (railPdfButton) {
      railPdfButton.setAttribute("aria-label", pdfTip);
      const tip = railPdfButton.querySelector(".deck-rail-tip");
      if (tip) tip.textContent = pdfTip;
    }
    if (mobileNav && !mobilePdfButton && !mobileNav.querySelector(".mobile-deck-pdf")) {
      mobilePdfButton = document.createElement("button");
      mobilePdfButton.type = "button";
      mobilePdfButton.className = "mobile-deck-pdf";
      mobilePdfButton.dataset.deckAction = "pdf";
      mobilePdfButton.textContent = "PDF";
      mobilePdfButton.addEventListener("click", triggerPdf);
      mobileNav.insertBefore(mobilePdfButton, mobileNext?.parentNode === mobileNav ? mobileNext : null);
      mobileNav.classList.add("has-pdf");
    }
    if (mobilePdfButton) {
      mobilePdfButton.setAttribute("aria-label", pdfTip);
    }
  };

  return { formatActBadge, formatActTitle, formatOverviewHint, isZh, label, syncSlots, triggerPdf };
};

export const mountOverviewAndLocators = ({
  root,
  sections,
  actKeys,
  hasActs,
  actStartIndices,
  controls,
  sectionTitle,
  currentIndex,
  goTo,
}) => {
  const label = controls.label;
  let overviewDialog = null;
  let overviewTitleEl = null;
  let overviewHintEl = null;
  let overviewCloseEl = null;
  let overviewActsEl = null;

  const buildOverviewGrid = () => {
    if (!overviewActsEl) return;
    overviewActsEl.textContent = "";
    const activeIdx = currentIndex();
    if (hasActs) {
      const groups = [];
      const map = new Map();
      sections.forEach((sec, idx) => {
        const key = actKeys[idx] || "1";
        if (!map.has(key)) {
          const g = { key, sec, items: [] };
          map.set(key, g);
          groups.push(g);
        }
        map.get(key).items.push({ sec, idx });
      });
      overviewActsEl.dataset.cols = String(Math.min(5, Math.max(1, groups.length)));
      for (const group of groups) {
        const col = document.createElement("div");
        col.className = "bp-overview-act";
        const head = document.createElement("div");
        head.className = "bp-overview-act-head";
        const badge = controls.formatActBadge(group.sec);
        const title = controls.formatActTitle(group.sec);
        const hasPrefix =
          badge &&
          title &&
          (title === badge ||
            title.startsWith(`${badge} `) ||
            title.startsWith(`${badge}\u00b7`) ||
            title.startsWith(`${badge}:`) ||
            title.startsWith(`${badge}\uff1a`));
        head.textContent = badge && title ? (hasPrefix ? title : `${badge} \u00b7 ${title}`) : (title || badge);
        col.appendChild(head);
        for (const item of group.items) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "bp-overview-item" + (item.idx === activeIdx ? " is-current" : "");
          const numEl = document.createElement("span");
          numEl.className = "bp-overview-num";
          numEl.textContent = String(item.idx + 1).padStart(2, "0");
          const labelEl = document.createElement("span");
          labelEl.textContent = sectionTitle(item.sec, item.idx);
          btn.append(numEl, labelEl);
          btn.addEventListener("click", () => {
            if (overviewDialog && overviewDialog.open) overviewDialog.close();
            goTo(item.idx);
          });
          col.appendChild(btn);
        }
        overviewActsEl.appendChild(col);
      }
    } else {
      overviewActsEl.dataset.cols = "3";
      sections.forEach((sec, idx) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-overview-item" + (idx === activeIdx ? " is-current" : "");
        const numEl = document.createElement("span");
        numEl.className = "bp-overview-num";
        numEl.textContent = String(idx + 1).padStart(2, "0");
        const labelEl = document.createElement("span");
        labelEl.textContent = sectionTitle(sec, idx);
        btn.append(numEl, labelEl);
        btn.addEventListener("click", () => {
          if (overviewDialog && overviewDialog.open) overviewDialog.close();
          goTo(idx);
        });
        overviewActsEl.appendChild(btn);
      });
    }
  };

  const syncOverviewLabels = () => {
    if (!overviewDialog) return;
    overviewDialog.setAttribute("aria-label", label("chapterOverview"));
    if (overviewTitleEl) overviewTitleEl.textContent = label("chapterOverview");
    if (overviewHintEl) overviewHintEl.textContent = controls.formatOverviewHint([...actStartIndices.keys()]);
    if (overviewCloseEl) {
      overviewCloseEl.textContent = label("closeDialog");
      overviewCloseEl.setAttribute("aria-label", label("closeDialog"));
    }
    if (overviewDialog.open) buildOverviewGrid();
  };

  const toggleOverview = () => {
    if (!overviewDialog) return;
    if (overviewDialog.open) {
      overviewDialog.close();
      return;
    }
    syncOverviewLabels();
    buildOverviewGrid();
    overviewDialog.showModal();
  };

  if (root.dataset.deckOverview !== "off" && !document.getElementById("chapter-grid-dialog")) {
    overviewDialog = document.createElement("dialog");
    overviewDialog.className = "bp-deck-dialog bp-overview-dialog";
    overviewDialog.setAttribute("aria-label", label("chapterOverview"));
    const head = document.createElement("div");
    head.className = "bp-dialog-head";
    const meta = document.createElement("div");
    overviewTitleEl = document.createElement("strong");
    overviewTitleEl.className = "bp-dialog-title";
    overviewHintEl = document.createElement("span");
    overviewHintEl.className = "bp-dialog-sub";
    meta.append(overviewTitleEl, overviewHintEl);
    overviewCloseEl = document.createElement("button");
    overviewCloseEl.type = "button";
    overviewCloseEl.className = "bp-dialog-btn";
    overviewCloseEl.addEventListener("click", () => overviewDialog.close());
    head.append(meta, overviewCloseEl);
    overviewActsEl = document.createElement("div");
    overviewActsEl.className = "bp-overview-acts";
    overviewDialog.append(head, overviewActsEl);
    overviewDialog.addEventListener("click", (event) => {
      if (event.target === overviewDialog) overviewDialog.close();
    });
    document.body.appendChild(overviewDialog);
    syncOverviewLabels();
  }

  const locators = [];
  const syncLocators = () => {
    const total = String(sections.length).padStart(2, "0");
    const openHint = label("openOverview");
    locators.forEach(({ sec, idx, btn, interactive }) => {
      const badge = controls.formatActBadge(sec);
      const num = String(idx + 1).padStart(2, "0");
      btn.textContent = badge ? `${badge} \u00b7 ${num} / ${total}` : `${num} / ${total}`;
      if (interactive) {
        btn.setAttribute("aria-label", `${btn.textContent} \u00b7 ${openHint}`);
        btn.title = openHint;
      }
    });
  };

  if (root.dataset.deckLocator !== "off") {
    const interactive = Boolean(overviewDialog);
    sections.forEach((sec, idx) => {
      if (sec.querySelector(":scope > .chapter-locator")) return;
      const btn = document.createElement(interactive ? "button" : "span");
      if (interactive) {
        btn.type = "button";
        btn.className = "chapter-locator";
        btn.addEventListener("click", () => {
          if (overviewDialog) toggleOverview();
        });
      } else {
        btn.className = "chapter-locator is-static";
      }
      if (sec.dataset.locator === "off") {
        btn.hidden = true;
      }
      sec.appendChild(btn);
      locators.push({ sec, idx, btn, interactive });
    });
    syncLocators();
  }

  return { overviewDialog, toggleOverview, syncLocators, syncOverviewLabels };
};
