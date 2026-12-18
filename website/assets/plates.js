import {mark} from './brands.js'

export function cutaway(page,parts,t,esc){
 const keys=list=>list.map(k=>`<kbd>${k}</kbd>`).join('')
 const steps=[
  [t('安装来源','Install from'),`<span class="packages">${mark('homebrew',20,'Homebrew')}<span>${t('或','or')}</span>${mark('github',19,'GitHub')}</span><span class="trunk"></span>${mark('recall',24,'Recall')}`],
  [t('预览并打开','Preview and open'),keys(['↑','↓'])+'<span class="trunk"></span>'+keys(['Enter'])],
  [t('清除全部筛选','Clear all filters'),keys(['Ctrl+F'])+'<span class="trunk"></span>'+keys(['c'])+'<span class="trunk"></span>'+keys(['Esc'])]
 ]
 return `<div class="cutaway">${parts.map((part,i)=>{
   const [title,items]=steps[i]||[part.label,'']
   return `<a class="sheet" href="#${page}/${i+1}" aria-label="${esc(part.label)}">
     <span class="node" aria-hidden="true"></span><span class="step-name">${title===part.label?esc(title):title}</span>
     <span class="route-keys">${items}</span>
    </a>`
 }).join('')}</div>`
}
