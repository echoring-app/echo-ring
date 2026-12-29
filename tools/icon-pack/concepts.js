// 12 original drawings, 64x64, on the same tile as the restyled game-icons
const T=(id,a,b,body)=>`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><radialGradient id="g" cx=".5" cy=".2" r="1"><stop offset="0" stop-color="${a}"/><stop offset="1" stop-color="${b}"/></radialGradient><clipPath id="c"><rect x="1" y="1" width="62" height="62" rx="15"/></clipPath></defs><rect x="1" y="1" width="62" height="62" rx="15" fill="url(#g)"/><g clip-path="url(#c)">${body}</g></svg>`;
const px=(rows,pal,s,ox,oy)=>rows.map((r,y)=>[...r].map((c,x)=>pal[c]?`<rect x="${ox+x*s}" y="${oy+y*s}" width="${s+.05}" height="${s+.05}" fill="${pal[c]}"/>`:'').join('')).join('');
const C=[
['Tactical shooter','Counter-Strike 2, Rainbow Six',T('a','#f2a33c','#8a3d0c',`
 <rect x="12" y="22" width="40" height="28" rx="4" fill="#3a2a22"/><rect x="12" y="20" width="40" height="27" rx="4" fill="#5b4636"/>
 <rect x="15" y="23" width="9" height="21" rx="2" fill="#d9b98a"/><rect x="40" y="23" width="9" height="21" rx="2" fill="#d9b98a"/>
 <rect x="22" y="26" width="20" height="13" rx="2" fill="#151a1f"/><path d="M26 29v7M30.500 29h4v3.500h-4v3.500h4M38 29v7" fill="none" stroke="#ff4a3d" stroke-width="2"/>
 <path d="M19 20c0-9 10-9 13-5s11 4 12 5" fill="none" stroke="#e23c32" stroke-width="3"/><path d="M25 20c2-5 9-6 12 0" fill="none" stroke="#5fd0ff" stroke-width="3"/>`)],
['Block building','Minecraft, Terraria',T('b','#8fe0d0','#17635f',`<path d="M21 33l12 6-12 6-12-6z" fill="#ffd98a"/><path d="M9 39l12 6v12l-12-6z" fill="#e8962e"/><path d="M33 39l-12 6v12l12-6z" fill="#b9661a"/><path d="M45 33l12 6-12 6-12-6z" fill="#ffb3a0"/><path d="M33 39l12 6v12l-12-6z" fill="#ee5a45"/><path d="M57 39l-12 6v12l12-6z" fill="#b1302c"/><path d="M33 15l12 6-12 6-12-6z" fill="#fff"/><path d="M21 21l12 6v12l-12-6z" fill="#c9d6ee"/><path d="M45 21l-12 6v12l12-6z" fill="#8fa3cc"/>`)],
['Battle royale','Fortnite, Apex Legends',T('c','#8f7bff','#35208f',`
 <path d="M10 29a22 20 0 0 1 44 0c-3-3-8-3-11 0-3-3-8-3-11 0-3-3-8-3-11 0-3-3-8-3-11 0z" fill="#ff6b4a"/><path d="M21 29c0-10 4-17 11-20 7 3 11 10 11 20-3-3-8-3-11 0-3-3-8-3-11 0z" fill="#ffe3b0"/>
 <path d="M11 29l14 13M53 29L39 42M22 29l6 13M42 29l-6 13" stroke="#fff" stroke-width="1.500"/>
 <rect x="22" y="41" width="20" height="16" rx="2" fill="#c98a3c"/><path d="M22 49h20M32 41v16" stroke="#7a4a17" stroke-width="3"/>`)],
['Pan save','PUBG',T('d','#ffd45e','#c46a0a',`
 <path d="M37 37l17 17" stroke="#3a2418" stroke-width="8" stroke-linecap="round"/><circle cx="27" cy="27" r="19" fill="#23282e"/><circle cx="27" cy="26" r="15" fill="#4b545d"/><path d="M15 22a13 13 0 0 1 12-9" stroke="#9aa6b0" stroke-width="3" fill="none" stroke-linecap="round"/>
 <path d="M31 24l3-6 2 6 6-2-3 5 5 3-6 1 1 6-5-4-4 4 0-6-5-2 5-2z" fill="#fff3c4" transform="translate(-4 1)"/>`)],
['Lane battle','League of Legends, Dota 2',T('e','#3aa0b8','#0d3a56',`<path d="M6 58h52l-6-8H12z" fill="#0b2a3e"/><path d="M22 50l3-24h14l3 24z" fill="#cfd9e2"/><path d="M32 26h7l3 24H32z" fill="#93a5b5"/><path d="M19 26v-8h6v4h4v-4h6v4h4v-4h6v8z" fill="#e6edf3"/><path d="M28 50v-8a4 4 0 0 1 8 0v8z" fill="#233746"/><path d="M32 17V5l12 4-12 4" fill="#ffc83d" stroke="#ffc83d" stroke-width="2" stroke-linejoin="round"/><path d="M4 46l11-11M10 48l-5-5" stroke="#ffc83d" stroke-width="3" stroke-linecap="round"/><path d="M60 46L49 35M54 48l5-5" stroke="#ff6b5a" stroke-width="3" stroke-linecap="round"/>`)],
['Agent duel','Valorant, Overwatch',T('f','#ff8079','#8d1230',`
 <g fill="#fff"><path d="M32 7l6 20-6 9-6-9z"/><path d="M32 7v29l-6-9z" fill="#c9d3dc"/></g><rect x="29.500" y="35" width="5" height="13" fill="#2a1a24"/><circle cx="32" cy="52" r="4" fill="none" stroke="#2a1a24" stroke-width="3"/>
 <g transform="rotate(-38 32 54)"><path d="M32 9l5 18-5 8-5-8z" fill="#ffd0cb"/><rect x="30" y="34" width="4" height="13" fill="#2a1a24"/></g><g transform="rotate(38 32 54)"><path d="M32 9l5 18-5 8-5-8z" fill="#ffd0cb"/><rect x="30" y="34" width="4" height="13" fill="#2a1a24"/></g>`)],
['Car football','Rocket League',T('g','#4fb4ff','#123a9c',`
 <circle cx="44" cy="21" r="13" fill="#f4f6f8"/><path d="M44 14l6 4.500-2.300 7h-7.400L38 18.500z" fill="#39424d"/><path d="M44 8v6M56 17l-6 2M51 32l-3-6M37 32l3-6M32 17l6 2" stroke="#39424d" stroke-width="2"/>
 <path d="M4 48l12-7-2 5 6 2-6 3 2 5z" fill="#ffb02e"/><path d="M15 50v-7l8-2 6-7h10l5 8 7 3v5z" fill="#ff5a36"/><path d="M27 41l4-5h6l3 5z" fill="#152033"/><circle cx="24" cy="51" r="5" fill="#152033"/><circle cx="43" cy="51" r="5" fill="#152033"/><circle cx="24" cy="51" r="2" fill="#cfd8e2"/><circle cx="43" cy="51" r="2" fill="#cfd8e2"/>`)],
['Machine raid','ARC Raiders, Helldivers 2',T('h','#e9c08a','#7a3a22',`
 <path d="M18 38L8 56M46 38l10 18M25 42l-5 16M39 42l5 16" stroke="#2d3136" stroke-width="5" stroke-linecap="round"/><path d="M12 32a20 17 0 0 1 40 0l-5 11H17z" fill="#59636c"/><path d="M12 32a20 17 0 0 1 20-17v28H17z" fill="#7b8791"/>
 <rect x="16" y="26" width="32" height="10" rx="5" fill="#1b1f23"/><circle cx="32" cy="31" r="7" fill="#1b1f23"/><circle cx="32" cy="31" r="4.500" fill="#ff4631"/><circle cx="30.500" cy="29.500" r="1.400" fill="#fff"/><path d="M32 15V7" stroke="#2d3136" stroke-width="3"/><circle cx="32" cy="7" r="2.500" fill="#ff4631"/>`)],
['Crime spree','GTA V',T('i','#ff9d6b','#7a1f7c',`
 <circle cx="32" cy="34" r="17" fill="#ffd86b"/><rect y="42" width="64" height="22" fill="#3b1250"/><path d="M0 50h64" stroke="#ff9d6b" stroke-width="2" stroke-dasharray="7 5"/>
 <path d="M45 48c0-12-1-19-4-26" stroke="#2a0c3a" stroke-width="4" fill="none"/><path d="M41 22c-9-5-16-1-18 5 6-4 12-4 18-5zm0 0c-4-9-12-9-16-6 7 0 12 2 16 6zm0 0c2-9 10-10 15-7-6 1-11 3-15 7zm0 0c8-3 15 1 16 8-5-5-10-7-16-8z" fill="#2a0c3a"/>
 <path d="M8 49v-6l6-1 5-6h11l6 6 5 2v5z" fill="#38d6d0"/><circle cx="16" cy="50" r="4" fill="#16081f"/><circle cx="33" cy="50" r="4" fill="#16081f"/>`)],
['Hidden traitor','Among Us, Lethal Company',T('j','#8fa3b8','#2c3b52',`<path d="M14 16c12 4 24 4 36 0 2 18-4 34-18 40C18 50 12 34 14 16z" fill="#f6efe0"/><path d="M32 19c6 0 12-1 18-3 2 18-4 34-18 40z" fill="#d6293f"/><path d="M19 29q5-5 9 0q-4 4-9 0z" fill="#24303f"/><path d="M36 31l10-5q0 7-5 7z" fill="#fff"/><path d="M22 40q4 7 10 7" fill="none" stroke="#24303f" stroke-width="3" stroke-linecap="round"/><path d="M32 47q5-6 10-6" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round"/>`)],
['Night hunt','Dead by Daylight, Phasmophobia',T('k','#5a6f9c','#10142b',`
 <circle cx="38" cy="25" r="17" fill="#f3ead0"/><circle cx="44" cy="20" r="3" fill="#d8cba6"/><circle cx="34" cy="31" r="2" fill="#d8cba6"/><path d="M0 50c12-8 20-3 30-5s22-5 34 2v17H0z" fill="#090b18"/>
 <path d="M22 50V24l-9-11M22 33l9-9M22 27l-10 1M31 24V14M31 24l7-2" stroke="#090b18" stroke-width="4" fill="none" stroke-linecap="round"/><path d="M42 47v-6a5 5 0 0 1 10 0v6z" fill="#090b18"/><circle cx="45.500" cy="41" r="1.200" fill="#ff4631"/><circle cx="49" cy="41" r="1.200" fill="#ff4631"/>`)],
['Cosy farm','Stardew Valley, Farming Simulator',T('l','#9fd8f2','#3c8fc0',`
 <path d="M0 52h64v12H0z" fill="#7a4a26"/><path d="M0 52c8-4 14 0 20-1s12-3 20 0 14-2 24 1v3H0z" fill="#955f34"/><path d="M19 28c0-7 26-7 26 0 0 12-8 17-13 28-5-11-13-16-13-28z" fill="#ff8a3c"/><path d="M19 28c0-3 5-5 10-5-3 10-1 20 3 33-5-11-13-16-13-28z" fill="#ffb067"/><path d="M36 34h7M34 41h5" stroke="#c9551a" stroke-width="2" stroke-linecap="round"/>
 <path d="M32 26C22 23 18 14 20 9c6 2 10 8 12 17zm0 0C30 16 31 9 35 5c4 6 2 14-3 21zm0 0c3-9 8-14 14-15 1 7-5 13-14 15z" fill="#3fa54a"/>`)],
];module.exports={C,T};
