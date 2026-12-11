// Bundled native adapter. It reads visible controls; it never calls Sony account APIs.
((token) => {
  const visible = e => e && e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
  const text = e => (e?.innerText || e?.textContent || '').trim().replace(/\s+/g, ' ');
  let roots=[document];
  const all = selector => roots.flatMap(root=>[...root.querySelectorAll(selector)]).filter(visible);
  const canonical = u => {const v=new URL(u);return v.origin+v.pathname;};
  let attemptedOffer=false, attemptedCheckout=false;
  const emit=value=>{
    if(window===top)window.ipc.postMessage(JSON.stringify(value));
    else parent.postMessage({hrPsnToken:token,hrPsnObservation:value},'*');
  };
  addEventListener('message', event => {
    const a=event.data;
    if(a?.hrPsnToken!==token)return;
    roots=[document];
    for(let i=0;i<roots.length && i<100;i++)for(const element of roots[i].querySelectorAll('*'))if(element.shadowRoot)roots.push(element.shadowRoot);
    if(window===top && a?.hrPsnToken===token && a.hrPsnObservation &&
       all('iframe').some(f=>f.contentWindow===event.source) &&
       (event.origin==='https://checkout.playstation.com' ||
        (['hrpsnfixture:','http:'].includes(location.protocol) && ['localhost','hrpsnfixture.localhost'].includes(location.hostname)))){
      emit(a.hrPsnObservation);return;
    }
    if (!a || a.hrPsnToken!==token || !['inspect','offer','checkout','catalog','next'].includes(a.mode)) return;
    if (window===top && event.source!==window) return;
    if (window!==top && event.source!==parent) return;
    if (a.mode==='catalog' || a.mode==='next') {
      if (location.hostname!=='store.playstation.com' || !location.pathname.includes('/category/50140526-145d-46be-9e23-c1fee7290df2/')) return;
      const next=all('button').find(b=>b.getAttribute('aria-label')==='Go to next page' && !b.disabled);
      if (a.mode==='next') {next?.click(); return;}
      const cards=all('a[href*="/product/"]').map(link=>{
        const lines=(link.innerText||'').split('\n').map(s=>s.trim()).filter(Boolean);
        const name=link.querySelector('[data-qa$="#product-name"]');
        return {url:link.href,title:text(name)||lines[0]||'',price:lines.find(s=>/^\$\d+[\d,.]*$/.test(s))||null,platforms:lines.filter(s=>['PS4','PS5'].includes(s))};
      }).filter(c=>c.title && c.title.length<=200);
      if(cards.length) emit({catalog:{url:canonical(location.href),cards,page:Number(location.pathname.split('/').filter(Boolean).pop()),has_next:!!next}});
      return;
    }
    const fixture=a.fixture && ['localhost','hrpsnfixture.localhost'].includes(location.hostname) && /^(hrpsnfixture:|http:)$/.test(location.protocol);
    const checkout=location.hostname==='checkout.playstation.com' || (fixture && location.pathname==='/checkout');
    const url=fixture?(checkout?'https://checkout.playstation.com/unified/cart?sku=SYNTHETIC-DEMO-0-U001':a.url):(checkout?location.href:canonical(location.href));
    let account=all('a[href*="entry=psn_profile"]')[0];
    const accountLabel=account?.getAttribute('aria-label')||text(account);
    const send=(signal,extra={})=>emit({reading:{url,signal,account_label:accountLabel,titles:[],total:null,...extra}});
    if(all('iframe').some(f=>/captcha|arkose|hcaptcha|recaptcha/i.test(f.src+' '+f.title))){send('challenge');return;}
    if(all('input[type="password"],input[autocomplete="one-time-code"]').length){send('sign_in');return;}
    if(all('input[type="checkbox"]').some(e=>!e.checked) && /agree|accept|terms/i.test(document.body.innerText)){send('agreement');return;}
    if(all('[role="alert"]').some(e=>/something went wrong|too many|try again later|error/i.test(text(e)))){send('error');return;}
    if(window===top && !checkout) {
      if(!fixture && canonical(location.href)!==a.url) return;
      const frames=all('iframe').filter(f=>fixture || f.src.startsWith('https://checkout.playstation.com/'));
      if(frames.length>1){send('error');return;}
      if(frames.length===1) {
        if(a.mode==='inspect'||a.mode==='checkout')
          frames[0].contentWindow?.postMessage(a,fixture?'*':'https://checkout.playstation.com');
        return;
      }
    }
    if(checkout) {
      if(!fixture) {
        const page=new URL(location.href);
        const sku=page.searchParams.getAll('sku');
        const product=new URL(a.url).pathname.split('/').pop();
        if(page.origin!=='https://checkout.playstation.com'||page.pathname!=='/unified/cart'||
           sku.length!==1||!product||!sku[0].startsWith(product+'-')){send('error');return;}
      }
      const buttons=all('button').filter(b=>text(b)==='Confirm Purchase');
      const confirm=buttons.length===1 && buttons[0];
      if(!confirm || confirm.disabled){send('loading');return;}
      const titles=all('button[aria-label^="Remove "]').map(b=>b.getAttribute('aria-label').replace(/^Remove /,'').replace(/ from cart$/,''));
      const lines=document.body.innerText.split('\n').map(s=>s.trim()).filter(Boolean);
      const index=lines.findIndex(s=>/^Total \(1 item\)$/.test(s));
      const total=index>=0?lines[index+1]:null;
      if(a.mode==='checkout') {
        if(attemptedCheckout || titles.length!==1 || titles[0]!==a.title || total!=='$0.00') return;
        attemptedCheckout=true;confirm.click();return;
      }
      send('checkout',{titles,total});return;
    }
    if(!fixture && canonical(location.href)!==a.url) return;
    const main=all('[data-qa="mfeCtaMain"]')[0];
    if(!main){send('loading');return;}
    if(!accountLabel){
      const button=all('button').find(b=>b.querySelector('img[alt="Account"]'));
      if(!button && all('button,a').some(e=>/^Sign In$/i.test(text(e)))){send('sign_in');return;}
      if(button && button.getAttribute('aria-expanded')!=='true')button.click();
      send('loading');return;
    }
    if(text(main)==='Owned'){send('owned');return;}
    if(/Not available for purchase/.test(text(main))){send('unavailable');return;}
    const action=main.querySelector('[data-qa="mfeCtaMain#cta#action"]');
    const price=main.querySelector('[data-qa="mfeCtaMain#offer0#finalPrice"]');
    if(all('[data-qa="mfeCtaMain"]').some(m=>text(m.querySelector('[data-qa="mfeCtaMain#offer0#finalPrice"]'))!==text(price)||text(m.querySelector('[data-qa="mfeCtaMain#cta#action"]'))!==text(action))){send('error');return;}
    if(/^(Download from Library|In library)$/.test(text(action))){send('owned');return;}
    if(!action || action.disabled || text(action)==='In Cart'){send('loading');return;}
    if(!/^(Free|\$0\.00)$/.test(text(price)) || !/^Add to (Library|Cart)$/.test(text(action))){send('paid');return;}
    if(a.mode==='offer'){
      if(attemptedOffer)return;
      attemptedOffer=true;action.click();return;
    }
    send(text(action)==='Add to Library'?'zero_library':'zero_cart');
  });
})(__HR_TOKEN__);
