(() => {
  const scriptSrc =
    document.currentScript?.src ||
    document.querySelector('script[src*="theme.js"]')?.src ||
    "";
  const head = document.head;
  if (head) {
    const stylesheets = [
      { href: "https://cdn.jsdelivr.net/npm/misans@4.1.0/lib/Normal/MiSans-Regular.min.css", crossOrigin: "anonymous" },
      { href: "https://cdn.jsdelivr.net/npm/misans@4.1.0/lib/Normal/MiSans-Medium.min.css", crossOrigin: "anonymous" },
      { href: "https://cdn.jsdelivr.net/npm/misans@4.1.0/lib/Normal/MiSans-Semibold.min.css", crossOrigin: "anonymous" },
      { href: "https://cdn.jsdelivr.net/npm/misans@4.1.0/lib/Normal/MiSans-Bold.min.css", crossOrigin: "anonymous" },
      { href: "https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500;600&display=swap" },
    ];
    const existing = new Set(
      Array.from(head.querySelectorAll('link[rel="stylesheet"]')).map((node) => node.getAttribute("href") || node.href)
    );
    for (const spec of stylesheets) {
      if (existing.has(spec.href)) continue;
      const link = document.createElement("link");
      link.rel = "stylesheet";
      if (spec.crossOrigin) link.crossOrigin = spec.crossOrigin;
      link.href = spec.href;
      head.appendChild(link);
    }
  }

  const parseRgb = (color) => {
    const match = color && color.match(/rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+))?\s*\)/i);
    if (!match) return null;
    const alpha = match[4] === undefined ? 1 : Number.parseFloat(match[4]);
    return {
      r: Number.parseFloat(match[1]),
      g: Number.parseFloat(match[2]),
      b: Number.parseFloat(match[3]),
      a: Number.isFinite(alpha) ? alpha : 1,
    };
  };

  const relativeLuminance = ({ r, g, b }) => {
    const toLinear = (v) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * toLinear(r) + 0.7152 * toLinear(g) + 0.0722 * toLinear(b);
  };

  const surfaceTone = (el) => {
    const bodyBg = parseRgb(getComputedStyle(document.body).backgroundColor) || { r: 255, g: 255, b: 255, a: 1 };
    const ownBg = parseRgb(getComputedStyle(el).backgroundColor);
    const effective = ownBg && ownBg.a > 0.2 ? ownBg : bodyBg;
    return relativeLuminance(effective) < 0.35 ? "on-dark" : "on-light";
  };

  const start = () => {
    const root = document.documentElement;
    if (
      root.dataset.diagramActions !== "off" &&
      document.querySelector(".diagram-shell") &&
      !document.querySelector("script[data-bp-diagram-actions]")
    ) {
      const loader = document.createElement("script");
      loader.dataset.bpDiagramActions = "true";
      loader.src = new URL("./diagram-actions.js", scriptSrc || window.location.href).href;
      (document.head || root).appendChild(loader);
    }
    if (root.dataset.deckRail === "off") return;
    const selector = root.dataset.deckSelector || "main > .chapter[id], main > .slide[id], main > section[id]";
    const sections = [...document.querySelectorAll(selector)].filter((el) => el instanceof HTMLElement);
    if (sections.length < 2) return;

    const isZh = () => (root.lang || "").toLowerCase().startsWith("zh");
    const zhDefaults = {
      backToTop: "\u56de\u5230\u9876\u90e8",
      exitFullscreen: "\u9000\u51fa\u5168\u5c4f",
      fullscreen: "\u5168\u5c4f",
      mobileSectionNavigation: "\u79fb\u52a8\u7aef\u7ae0\u8282\u5bfc\u822a",
      next: "\u4e0b\u4e00\u7ae0",
      sectionNavigation: "\u7ae0\u8282\u5bfc\u822a",
      separator: "\uff1a",
      switchLang: "Switch to English",
    };
    const enDefaults = {
      backToTop: "Back to top",
      exitFullscreen: "Exit fullscreen",
      fullscreen: "Fullscreen",
      mobileSectionNavigation: "Mobile chapter navigation",
      next: "Next",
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
    const collapse = (el) => (el?.textContent || "").replace(/\s+/g, " ").trim();

    const sectionTitle = (section, index) => {
      const explicit = section.getAttribute("data-rail-title");
      if (explicit && explicit.trim()) return explicit.trim();
      const heading = section.querySelector("h2, h1, .eyebrow");
      if (heading) return collapse(heading);
      return section.id || `Section ${index + 1}`;
    };

    const motion = matchMedia("(prefers-reduced-motion: reduce)");

    let rail = document.querySelector(".deck-rail");
    let track = null;
    let railFsButton = null;

    if (!rail) {
      rail = document.createElement("nav");
      rail.className = "deck-rail";
      rail.setAttribute("aria-label", label("sectionNavigation"));

      railFsButton = document.createElement("button");
      railFsButton.type = "button";
      railFsButton.className = "deck-rail-fs";
      railFsButton.dataset.rail = "fs";
      railFsButton.dataset.deckAction = "fullscreen";
      railFsButton.setAttribute("aria-label", label("fullscreen"));
      railFsButton.setAttribute("aria-pressed", "false");
      const fsTip = document.createElement("span");
      fsTip.className = "deck-rail-tip";
      fsTip.textContent = label("fullscreen");
      const fsIcon = document.createElement("span");
      fsIcon.className = "deck-rail-fs-icon";
      fsIcon.setAttribute("aria-hidden", "true");
      fsIcon.append(document.createElement("i"), document.createElement("i"));
      railFsButton.append(fsTip, fsIcon);

      track = document.createElement("div");
      track.className = "deck-rail-track";
      rail.append(railFsButton, track);
      document.body.appendChild(rail);
    }

    let mobileNav = document.querySelector(".mobile-deck-nav");
    let mobileCount = null;
    let mobileTitle = null;
    let mobileNext = null;
    if (!mobileNav) {
      mobileNav = document.createElement("nav");
      mobileNav.className = "mobile-deck-nav";
      mobileNav.setAttribute("aria-label", label("mobileSectionNavigation"));
      mobileCount = document.createElement("span");
      mobileCount.className = "mobile-deck-count";
      mobileCount.setAttribute("aria-live", "polite");
      mobileTitle = document.createElement("span");
      mobileTitle.className = "mobile-deck-title";
      mobileNext = document.createElement("button");
      mobileNext.type = "button";
      mobileNext.className = "mobile-deck-next";
      mobileNav.append(mobileCount, mobileTitle, mobileNext);
      document.body.appendChild(mobileNav);
    }

    const fullscreenButtons = [...document.querySelectorAll('[data-deck-action="fullscreen"]')];
    const sectionTones = sections.map((section) => surfaceTone(section));

    const currentIndex = () => {
      const scrollPad = Number.parseFloat(getComputedStyle(root).scrollPaddingTop) || 0;
      const y = window.scrollY + scrollPad + 36;
      let active = 0;
      for (let i = 0; i < sections.length; i += 1) {
        if (sections[i].offsetTop <= y) active = i;
        else break;
      }
      return active;
    };

    const syncRailTone = () => {
      if (!rail) return;
      const midY = window.scrollY + window.innerHeight * 0.5;
      let idx = 0;
      for (let i = 0; i < sections.length; i += 1) {
        if (sections[i].offsetTop <= midY) idx = i;
        else break;
      }
      rail.dataset.railTone = sectionTones[idx] || "on-light";
    };

    let current = Math.max(0, sections.findIndex((s) => "#" + s.id === location.hash));
    let trackHot = false;
    let ticks = [];

    const paintRestTicks = (index) => {
      ticks.forEach((tick, i) => {
        const dist = Math.abs(i - index);
        const w = dist === 0 ? 15 : dist === 1 ? 9 : 6;
        tick.style.setProperty("--tick-w", `${w}px`);
        tick.style.setProperty("--tick-h", "1.5px");
        tick.classList.toggle("active", dist === 0);
        tick.classList.remove("is-hot");
        if (dist === 0) tick.setAttribute("aria-current", "step");
        else tick.removeAttribute("aria-current");
      });
    };

    const magnifyTicks = (clientY) => {
      let closest = 0;
      let best = Infinity;
      ticks.forEach((tick, i) => {
        const r = tick.getBoundingClientRect();
        const d = Math.abs(clientY - (r.top + r.height / 2));
        if (d < best) {
          best = d;
          closest = i;
        }
      });
      ticks.forEach((tick, i) => {
        const r = tick.getBoundingClientRect();
        const center = r.top + r.height / 2;
        const factor = Math.max(0, 1 - Math.abs(clientY - center) / 38);
        const ease = factor * factor;
        tick.style.setProperty("--tick-w", `${(6 + 12 * ease).toFixed(2)}px`);
        tick.style.setProperty("--tick-h", `${(1.5 + 0.5 * ease).toFixed(2)}px`);
        tick.classList.toggle("is-hot", i === closest);
        tick.classList.toggle("active", i === closest);
      });
    };

    const syncUI = (index) => {
      current = index;
      syncRailTone();
      if (!trackHot && ticks.length) paintRestTicks(index);
      if (mobileCount && mobileTitle && mobileNext) {
        const isLast = index >= sections.length - 1;
        mobileCount.textContent = `${String(index + 1).padStart(2, "0")} / ${String(sections.length).padStart(2, "0")}`;
        mobileTitle.textContent = sectionTitle(sections[index], index);
        mobileNext.textContent = isLast ? `${label("backToTop")} ↑` : `${label("next")} ↓`;
        mobileNext.setAttribute(
          "aria-label",
          isLast ? label("backToTop") : `${label("next")}${label("separator")}${sectionTitle(sections[index + 1], index + 1)}`
        );
      }
    };

    const goTo = (index) => {
      const clamped = Math.max(0, Math.min(sections.length - 1, index));
      trackHot = false;
      syncUI(clamped);
      if (rail) rail.dataset.railTone = sectionTones[clamped] || "on-light";
      sections[clamped].scrollIntoView({ behavior: motion.matches ? "instant" : "smooth", block: "start" });
      try {
        history.replaceState(null, "", "#" + sections[clamped].id);
      } catch {}
    };

    if (track) {
      sections.forEach((section, index) => {
        const title = sectionTitle(section, index);
        const tick = document.createElement("button");
        tick.type = "button";
        tick.className = "deck-rail-tick";
        tick.setAttribute("aria-label", title);
        const tip = document.createElement("span");
        tip.className = "deck-rail-tip";
        tip.textContent = title;
        tick.appendChild(tip);
        tick.addEventListener("click", () => goTo(index));
        track.appendChild(tick);
      });
      ticks = [...track.querySelectorAll(".deck-rail-tick")];
      rail.addEventListener("mousemove", (event) => {
        const r = track.getBoundingClientRect();
        const inside = event.clientY >= r.top - 4 && event.clientY <= r.bottom + 4 && event.clientX >= r.left - 8 && event.clientX <= r.right + 8;
        if (inside) {
          trackHot = true;
          magnifyTicks(event.clientY);
        } else if (trackHot) {
          trackHot = false;
          paintRestTicks(currentIndex());
        }
      });
      rail.addEventListener("mouseleave", () => {
        trackHot = false;
        paintRestTicks(currentIndex());
      });
    }

    if (mobileNext) {
      mobileNext.addEventListener("click", () => {
        const idx = currentIndex();
        goTo(idx >= sections.length - 1 ? 0 : idx + 1);
      });
    }

    const syncFullscreen = () => {
      const active = Boolean(document.fullscreenElement);
      fullscreenButtons.forEach((btn) => {
        btn.setAttribute("aria-pressed", String(active));
        btn.setAttribute("aria-label", active ? label("exitFullscreen") : label("fullscreen"));
        const tip = btn.querySelector(".deck-rail-tip");
        if (tip) tip.textContent = active ? label("exitFullscreen") : label("fullscreen");
      });
    };

    const toggleFullscreen = async (trigger) => {
      if (!document.fullscreenEnabled) return;
      try {
        if (document.fullscreenElement) await document.exitFullscreen();
        else await document.documentElement.requestFullscreen();
        if (trigger) trigger.removeAttribute("data-deck-error");
      } catch {
        if (trigger) {
          trigger.dataset.deckError = "fullscreen-unavailable";
          trigger.setAttribute("aria-pressed", "false");
        }
      }
    };

    fullscreenButtons.forEach((btn) => {
      if (!document.fullscreenEnabled) btn.hidden = true;
      btn.addEventListener("click", () => toggleFullscreen(btn));
    });

    document.addEventListener("fullscreenchange", syncFullscreen);
    window.addEventListener("scroll", () => syncUI(currentIndex()), { passive: true });
    window.addEventListener("resize", syncRailTone, { passive: true });

    document.addEventListener("keydown", (event) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
      if (event.target instanceof Element && event.target.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])')) return;

      if (event.key === "f" || event.key === "F") {
        event.preventDefault();
        toggleFullscreen(railFsButton || fullscreenButtons[0]);
        return;
      }

      const isSpace = event.key === " " || event.code === "Space";
      if (isSpace) {
        if (
          event.target instanceof Element &&
          event.target.closest('button, a[href], summary, audio, video, [role="button"], [role="link"], [role="checkbox"], [role="switch"], [role="tab"], [role="menuitem"], [role="option"]')
        ) {
          return;
        }
        event.preventDefault();
        goTo(event.shiftKey ? currentIndex() - 1 : currentIndex() + 1);
        return;
      }

      if (event.shiftKey) return;

      if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && event.target instanceof HTMLElement) {
        const scroller = event.target.closest('[tabindex]:not([tabindex="-1"])');
        if (scroller instanceof HTMLElement && scroller.scrollWidth > scroller.clientWidth + 2) {
          return;
        }
      }

      const map = {
        ArrowDown: currentIndex() + 1,
        ArrowRight: currentIndex() + 1,
        PageDown: currentIndex() + 1,
        ArrowUp: currentIndex() - 1,
        ArrowLeft: currentIndex() - 1,
        PageUp: currentIndex() - 1,
        Home: 0,
        End: sections.length - 1,
      };
      if (map[event.key] !== undefined) {
        event.preventDefault();
        goTo(map[event.key]);
      }
    });

    let railLangButton = null;
    let mobileLangButton = null;

    const dispatchLangToggle = () => {
      document.dispatchEvent(new CustomEvent("blueprint:lang-toggle", { bubbles: true }));
    };

    const syncDeclarativeLang = () => {
      const code = (root.dataset.deckLangCode || "").trim();
      const tipText = (root.dataset.deckLangLabel || "").trim() || label("switchLang");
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
        return;
      }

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
        if (railFsButton && railFsButton.parentNode === rail) {
          rail.insertBefore(railLangButton, railFsButton);
        } else {
          rail.prepend(railLangButton);
        }
      }
      if (railLangButton) {
        railLangButton.setAttribute("aria-label", tipText);
        const tip = railLangButton.querySelector(".deck-rail-tip");
        const codeEl = railLangButton.querySelector(".deck-rail-lang-code");
        if (tip) tip.textContent = tipText;
        if (codeEl) codeEl.textContent = code;
      }

      if (mobileNav && !mobileLangButton && !mobileNav.querySelector(".mobile-deck-lang")) {
        mobileLangButton = document.createElement("button");
        mobileLangButton.type = "button";
        mobileLangButton.className = "mobile-deck-lang";
        mobileLangButton.dataset.deckAction = "lang";
        mobileLangButton.addEventListener("click", dispatchLangToggle);
        if (mobileNext && mobileNext.parentNode === mobileNav) {
          mobileNav.insertBefore(mobileLangButton, mobileNext);
        } else {
          mobileNav.appendChild(mobileLangButton);
        }
        mobileNav.classList.add("has-lang");
      }
      if (mobileLangButton) {
        mobileLangButton.setAttribute("aria-label", tipText);
        mobileLangButton.textContent = code;
      }
    };

    const refreshLabels = () => {
      if (rail) {
        rail.setAttribute("aria-label", label("sectionNavigation"));
        ticks.forEach((tick, idx) => {
          const title = sectionTitle(sections[idx], idx);
          tick.setAttribute("aria-label", title);
          const tip = tick.querySelector(".deck-rail-tip");
          if (tip) tip.textContent = title;
        });
      }
      if (mobileNav) {
        mobileNav.setAttribute("aria-label", label("mobileSectionNavigation"));
      }
      syncDeclarativeLang();
      syncFullscreen();
      syncUI(currentIndex());
    };

    if (typeof MutationObserver === "function") {
      const observer = new MutationObserver(refreshLabels);
      observer.observe(root, {
        attributes: true,
        attributeFilter: ["lang", "data-deck-labels", "data-deck-lang-code", "data-deck-lang-label"],
      });
    }
    document.addEventListener("blueprint:deck-refresh", refreshLabels);

    syncDeclarativeLang();
    syncUI(current);
    syncFullscreen();
  };

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start, { once: true });
  else start();
})();
