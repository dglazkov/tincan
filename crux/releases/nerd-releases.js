(()=>{const h=document,w=e=>"/nerd/releases/"+encodeURIComponent(e),T=async e=>{try{const t=await fetch(e,{signal:AbortSignal.timeout(2e4)});return t.ok?await t.json():null}catch{return null}},R=e=>{try{return localStorage.getItem(e)}catch{}},A={},I=e=>"nerd-releases."+e,v=e=>R(I(e))||A[e]||"",E=(e,t)=>!!t&&(v(e)?t>v(e):Date.now()-Date.parse(t)<14*864e5),m={},b=e=>m[e]||(m[e]=T(w(e)+"/newest.json").then(t=>{const o=t?.date||null;return o||delete m[e],o})),D="nerd-feedback.asked",C={},k=e=>C[e]=T(w(e)+".json").then(t=>{if(!t?.releases)return null;const o=(R(D)||"").split(" "),n=a=>!!a?.some(i=>o.includes(i));for(const a of t.releases){a.fixesAsked=a.fixes.map((i,s)=>n(a.fixesAsked?.[s]));for(const i of a.features){if(i.asked=n(i.asked),!i.clip)continue;const s=w(e)+"/"+encodeURIComponent(i.clip);i.video=s+".mp4",i.picture=s+".jpg"}}return t}),M=[],P=()=>M.forEach(e=>e());addEventListener("storage",P);const z=async e=>{const t=(await(C[e]||k(e)))?.releases[0]?.date;if(!(!t||t<v(e))){A[e]=t;try{localStorage.setItem(I(e),t)}catch{}P()}},r=(e,t="",...o)=>{const n=h.createElement(e);return t&&(n.className=t),n.append(...o),n},y=e=>e.split(/\*\*(\S(?:.*?\S)?)\*\*/).map((t,o)=>o%2?r("b","",t):h.createTextNode(t)),H=({video:e,picture:t,alt:o},n,a)=>{const i=matchMedia("(prefers-reduced-motion: reduce)");let s;const l=()=>{n.src||(n.poster=t,n.src=e)},d=()=>{l(),n.play().catch(()=>{})},c=()=>a.textContent=n.paused?"Play":"Pause";n.muted=n.loop=n.playsInline=!0,n.preload="none",n.role="img",n.ariaLabel=o||"";for(const p of["play","pause"])n.addEventListener(p,c);a.addEventListener("click",()=>{s=!n.paused,s?n.pause():d()}),c(),new IntersectionObserver((p,g)=>{p.some(f=>f.isIntersecting)&&(g.disconnect(),l())},{scrollMargin:"400px"}).observe(n),new IntersectionObserver(p=>{p.at(-1).intersectionRatio<.5?n.pause():!s&&!i.matches&&d()},{threshold:.5}).observe(n)},j=`
:host { all: initial; }
.panel {
  --bg: #ffffff; --fg: #1f1f1f; --dim: #5f6368; --line: rgba(0, 0, 0, 0.12); --well: #f3f4f6; --ring: #1a73e8;
  position: fixed; right: 16px; bottom: 16px; z-index: 2147483647; box-sizing: border-box;
  width: min(480px, calc(100vw - 32px)); max-height: min(760px, calc(100vh - 32px)); max-height: min(760px, calc(100dvh - 32px));
  overflow: hidden auto; overscroll-behavior: contain; border: 1px solid var(--line); border-radius: 14px; outline: 0;
  background: var(--bg); color: var(--fg); box-shadow: 0 8px 28px rgba(0, 0, 0, 0.18), 0 1px 3px rgba(0, 0, 0, 0.1);
  font: 14px/1.5 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif; overflow-wrap: anywhere; color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  .panel {
    --bg: #202124; --fg: #e8eaed; --dim: #9aa0a6; --line: rgba(255, 255, 255, 0.14); --well: #2d2e31; --ring: #8ab4f8;
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5); color-scheme: dark;
  }
}
.head { position: sticky; top: 0; z-index: 1; display: flex; align-items: center; justify-content: space-between; gap: 12px;
  padding: 10px 8px 10px 20px; border-bottom: 1px solid var(--line); background: var(--bg); }
h2, h3, h4, p, ul, figure { margin: 0; }
h2 { font-size: 16px; line-height: 1.4; }
h3 { color: var(--dim); font-size: 13px; }
h4 { margin-bottom: 4px; font-size: 15px; line-height: 1.4; }
h2, h3, h4, b { font-weight: 600; }
article { display: grid; grid-template-columns: minmax(0, 1fr); gap: 20px; padding: 16px 20px 24px; }
article + article { border-top: 1px solid var(--line); }
article { content-visibility: auto; contain-intrinsic-size: auto 480px; }
.note { padding: 20px; color: var(--dim); }
.asked { color: var(--ring); font-size: 13px; font-weight: 600; }
ul { padding-left: 18px; }
li + li { margin-top: 6px; }
figure { display: grid; justify-items: end; gap: 6px; margin-top: 10px; }
video { display: block; width: 100%; max-height: 60vh; aspect-ratio: auto 16 / 10; border-radius: 8px; background: var(--well); }
button { all: unset; box-sizing: border-box; padding: 5px 14px; border-radius: 999px; background: var(--well); font-size: 13px;
  font-weight: 600; cursor: pointer; }
button:hover { box-shadow: inset 0 0 0 1px var(--line); }
button:focus-visible { outline: 2px solid var(--ring); outline-offset: 1px; }
.close { flex: none; display: grid; place-items: center; width: 36px; height: 36px; padding: 0; border-radius: 50%;
  background: none; color: var(--dim); font-size: 22px; font-weight: 400; line-height: 1; }
.close:hover { background: var(--well); color: var(--fg); box-shadow: none; }
`,F=e=>new Date(e).toLocaleDateString("en-US",{dateStyle:"long",timeZone:"UTC"}),L=e=>e?r("p","asked","You asked for this"):"",U=({date:e,features:t,also:o,fixes:n,fixesAsked:a})=>{const i=r("article","",r("h3","",F(e)));for(const s of t){const l=r("section","",r("h4","",s.title),L(s.asked),r("p","",...y(s.words)));if(s.clip){const[d,c]=[r("video"),r("button")];H(s,d,c),l.append(r("figure","",d,c))}i.append(l)}for(const[s,l,d]of[["Also new",o,[]],["Fixes",n,a]])l.length&&i.append(r("section","",r("h4","",s),r("ul","",...l.map((c,p)=>r("li","",...y(c),L(d[p]))))));return i};let u;const N="nerd-card";addEventListener(N,()=>u?.close(!0));const S=async(e,t)=>{if(u?.id==e)return u.focus();dispatchEvent(new Event(N));let o=t||h.activeElement;for(;!t&&o?.shadowRoot?.activeElement;)o=o.shadowRoot.activeElement;const n=r("div");n.id="nerd-releases";const a=new CSSStyleSheet;a.replaceSync(j);const i=n.attachShadow({mode:"open"});i.adoptedStyleSheets=[a];const s=r("h2","","What's new");s.id="title";const l=r("button","close","\xD7");l.ariaLabel="Close";const d=r("p","note","Loading\u2026");d.role="status";const c=r("div","panel",r("div","head",s,l),d);c.role="dialog",c.setAttribute("aria-labelledby",s.id),c.tabIndex=-1;const p={id:e,close(f){const x=!f||h.activeElement==n;n.remove(),u=void 0,x&&o?.isConnected&&o.focus()},focus:()=>l.focus()};l.addEventListener("click",()=>p.close());for(const f of["keydown","keypress","keyup"])c.addEventListener(f,x=>{x.stopPropagation(),f=="keydown"&&x.key=="Escape"&&p.close()});i.append(c),h.body.append(n),u=p,l.focus();const g=await k(e);u==p&&(g&&(s.textContent+=" in "+g.name),g?.releases.length?d.replaceWith(...g.releases.map(U)):d.textContent=g?"There's nothing new yet.":"The notes can't be loaded now. Close this, and try again later.",z(e))};window.nerdReleases||(window.nerdReleases={newest:b,isNew:async e=>E(e,await b(e)),get:k,opened:z,words:y,clip:H,open:e=>{S(e)},async button(e,t){const o=await b(e);if(!o)return;const n=r("span");n.dataset.nerdDot="",n.style.cssText="position:absolute;top:-3px;right:-3px;width:10px;height:10px;border-radius:50%;background:#1a73e8;pointer-events:none";const a=()=>{E(e,o)?(t.append(n),t.setAttribute("aria-description","Something new")):(n.remove(),t.removeAttribute("aria-description"))};getComputedStyle(t).position=="static"&&(t.style.position="relative"),t.addEventListener("click",()=>S(e,t)),M.push(a),a(),t.hidden=!1}});})();
