<script>
(function(){
  var MERMAID_CDN = 'https://cdn.jsdelivr.net/npm/mermaid@11.17.2/dist/mermaid.esm.min.mjs';
  var UNSAFE_TAGS = 'script,iframe,object,embed,foreignObject,audio,video,canvas,form,input,button,textarea,select,meta,link,base,image,feImage';
  var COUNTER = 0;
  var mermaidPromise = null;
  var renderQueue = Promise.resolve();

  function loadMermaid(){
    if(mermaidPromise) return mermaidPromise;
    mermaidPromise = import(MERMAID_CDN).then(function(mod){
      var m = mod && (mod.default || mod);
      if(!m || typeof m.render !== 'function') throw new Error('Mermaid unavailable');
      m.startOnLoad = false;
      m.initialize({
        startOnLoad: false,
        securityLevel: 'strict',
        secure: ['secure', 'securityLevel', 'startOnLoad', 'maxTextSize', 'maxEdges', 'htmlLabels'],
        htmlLabels: false,
        flowchart: { htmlLabels: false, useMaxWidth: true },
        sequence: { useMaxWidth: true },
        theme: 'neutral'
      });
      return m;
    });
    return mermaidPromise;
  }

  function sanitizeCssText(css){
    return css
      .replace(/@import[^;]*;?/gi, '')
      .replace(/url\(\s*(['"]?)(?!#)[^)]*\)/gi, 'none');
  }

  function sanitizeSvg(svgMarkup){
    if(typeof svgMarkup !== 'string' || !svgMarkup) return null;
    var doc = new DOMParser().parseFromString(svgMarkup, 'image/svg+xml');
    if(!doc || doc.querySelector('parsererror')) return null;
    var root = doc.documentElement;
    if(!root || root.tagName.toLowerCase() !== 'svg') return null;

    Array.prototype.slice.call(root.querySelectorAll(UNSAFE_TAGS)).forEach(function(el){
      if(el.parentNode) el.parentNode.removeChild(el);
    });

    var nodes = [root].concat(Array.prototype.slice.call(root.querySelectorAll('*')));
    for(var i = 0; i < nodes.length; i++){
      var node = nodes[i];
      if(node.tagName && node.tagName.toLowerCase() === 'style'){
        node.textContent = sanitizeCssText(node.textContent || '');
      }
      var attrs = Array.prototype.slice.call(node.attributes || []);
      for(var j = 0; j < attrs.length; j++){
        var attr = attrs[j];
        var name = attr.name.toLowerCase();
        var local = (attr.localName || attr.name).toLowerCase();
        if(name.indexOf('on') === 0){
          node.removeAttribute(attr.name);
        } else if(local === 'href' || local === 'src' || local === 'action' || local === 'formaction'){
          if((attr.value || '').trim().indexOf('#') !== 0){
            node.removeAttribute(attr.name);
          }
        } else if(name === 'style'){
          var cleaned = sanitizeCssText(attr.value || '');
          if(/expression\s*\(|-moz-binding/i.test(cleaned)){
            node.removeAttribute(attr.name);
          } else if(cleaned !== attr.value){
            node.setAttribute(attr.name, cleaned);
          }
        }
      }
    }
    return document.importNode(root, true);
  }

  function bindTabs(block, diagramEl, sourcePre){
    var tabs = Array.prototype.slice.call(block.querySelectorAll('[data-mermaid-view]'));
    function setView(view){
      var showCode = view === 'code';
      diagramEl.hidden = showCode;
      sourcePre.hidden = !showCode;
      tabs.forEach(function(tab){
        var active = tab.getAttribute('data-mermaid-view') === view;
        tab.classList.toggle('is-active', active);
        tab.setAttribute('aria-pressed', active ? 'true' : 'false');
      });
    }
    tabs.forEach(function(tab){
      tab.addEventListener('click', function(){
        setView(tab.getAttribute('data-mermaid-view') || 'diagram');
      });
    });
    setView('diagram');
  }

  function setFallback(block, toolbarEl, diagramEl, sourcePre){
    if(toolbarEl) toolbarEl.hidden = true;
    if(diagramEl){
      while(diagramEl.firstChild) diagramEl.removeChild(diagramEl.firstChild);
      diagramEl.hidden = true;
    }
    if(sourcePre) sourcePre.hidden = false;
    block.setAttribute('data-mermaid-state', 'fallback');
  }

  function cleanupTempNodes(renderId, diagramEl){
    [renderId, 'd' + renderId].forEach(function(id){
      var stray = document.getElementById(id);
      if(stray && (!diagramEl || !diagramEl.contains(stray)) && stray.parentNode){
        stray.parentNode.removeChild(stray);
      }
    });
  }

  async function renderBlock(mermaid, block){
    if(block.getAttribute('data-mermaid-state')) return;
    var toolbarEl = block.querySelector('[data-mermaid-toolbar]');
    var diagramEl = block.querySelector('[data-mermaid-diagram]');
    var sourcePre = block.querySelector('[data-mermaid-source]');
    var codeEl = sourcePre ? sourcePre.querySelector('code') : null;
    if(!diagramEl || !sourcePre || !codeEl){
      block.setAttribute('data-mermaid-state', 'fallback');
      return;
    }
    var source = codeEl.textContent || '';
    if(!source.trim()){
      setFallback(block, toolbarEl, diagramEl, sourcePre);
      return;
    }
    block.setAttribute('data-mermaid-state', 'rendering');
    COUNTER += 1;
    var renderId = 'recall-mermaid-' + COUNTER;
    try {
      var parsed = await mermaid.parse(source, { suppressErrors: true });
      if(!parsed){
        setFallback(block, toolbarEl, diagramEl, sourcePre);
        return;
      }
      var rendered = await mermaid.render(renderId, source);
      var svgNode = sanitizeSvg(rendered && rendered.svg);
      if(!svgNode){
        setFallback(block, toolbarEl, diagramEl, sourcePre);
        return;
      }
      while(diagramEl.firstChild) diagramEl.removeChild(diagramEl.firstChild);
      diagramEl.appendChild(svgNode);
      if(toolbarEl) toolbarEl.hidden = false;
      bindTabs(block, diagramEl, sourcePre);
      block.setAttribute('data-mermaid-state', 'rendered');
    } catch(_err){
      setFallback(block, toolbarEl, diagramEl, sourcePre);
    } finally {
      cleanupTempNodes(renderId, diagramEl);
    }
  }

  function collectBlocks(includeHidden){
    if(includeHidden){
      return Array.prototype.slice.call(document.querySelectorAll('[data-mermaid-block]:not([data-mermaid-state])'));
    }
    var panels = document.querySelectorAll('.session-panel');
    if(panels.length){
      var active = document.querySelector('.session-panel.is-active');
      if(!active) return [];
      return Array.prototype.slice.call(active.querySelectorAll('[data-mermaid-block]:not([data-mermaid-state])'));
    }
    return Array.prototype.slice.call(document.querySelectorAll('[data-mermaid-block]:not([data-mermaid-state])'));
  }

  function renderPending(includeHidden){
    var blocks = collectBlocks(includeHidden);
    if(!blocks.length) return;
    renderQueue = renderQueue.then(async function(){
      var mermaid;
      try {
        mermaid = await loadMermaid();
      } catch(_err){
        blocks.forEach(function(block){
          if(!block.getAttribute('data-mermaid-state')){
            setFallback(
              block,
              block.querySelector('[data-mermaid-toolbar]'),
              block.querySelector('[data-mermaid-diagram]'),
              block.querySelector('[data-mermaid-source]')
            );
          }
        });
        return;
      }
      for(var i = 0; i < blocks.length; i++){
        await renderBlock(mermaid, blocks[i]);
      }
    });
  }

  function boot(){
    if(!document.querySelector('[data-mermaid-block]')) return;
    renderPending(false);
    document.addEventListener('recall:panelchange', function(){ renderPending(false); });
    window.addEventListener('beforeprint', function(){ renderPending(true); });
  }

  function schedule(){
    if(!document.querySelector('[data-mermaid-block]')) return;
    if(typeof requestAnimationFrame === 'function'){
      requestAnimationFrame(function(){ setTimeout(boot, 0); });
    } else {
      setTimeout(boot, 0);
    }
  }

  if(document.readyState === 'loading') document.addEventListener('DOMContentLoaded', schedule);
  else schedule();
})();
</script>
