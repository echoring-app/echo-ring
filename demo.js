/* The clickable demo of Echo Ring. Every sound is worked out here, on a click: there are no sound files. */
(function(){
'use strict';
var root=document.getElementById('demo');if(!root)return;
var T=JSON.parse(document.getElementById('demo-text').textContent);
function t(k){var a=[].slice.call(arguments,1);return(T[k]||k).replace(/\{(\w*)\}/g,function(m,n){return n?a[0][n]:a.shift()})}

/* ---------- Sounds ---------- */
var R=44100,PI=Math.PI,N=function(k){return 261.63*Math.pow(2,k/12)};
function gen(d,f){var n=Math.round(d*R),x=new Float32Array(n);for(var i=0;i<n;i++)x[i]=f(i/R,i);return x}
function env(s,d,a,r){return Math.max(0,Math.min(1,s/(a||.005),(d-s)/(r||.08)))}
function tone(fs,d,shape,vol,vib,slide){var ph=fs.map(function(){return 0});return gen(d,function(s){var o=0;for(var k=0;k<fs.length;k++){
  ph[k]+=fs[k]*(1+(vib||0)*Math.sin(2*PI*6*s))*(slide?slide(s/d):1)/R;var p=ph[k]%1;o+=shape==='saw'?2*p-1:shape==='sq'?(p<.5?1:-1):Math.sin(2*PI*p)}
  return vol*o/fs.length*env(s,d)})}
function noise(d,decay,lp,vol){var y=0;return gen(d,function(s){y+=lp*(Math.random()*2-1-y);return vol*y*Math.exp(-decay*s)*env(s,d,.001)})}
function join(xs){var n=0,o;xs.forEach(function(x){n+=x.length});o=new Float32Array(n);n=0;xs.forEach(function(x){o.set(x,n);n+=x.length});return o}
function gap(d){return new Float32Array(Math.round(d*R))}
function at(d,x){return join([gap(d),x])}
function mix(xs){var o=new Float32Array(Math.max.apply(null,xs.map(function(x){return x.length})));xs.forEach(function(x){for(var i=0;i<x.length;i++)o[i]+=x[i]});return o}
function notes(seq,shape,vol){return join(seq.map(function(q){return tone(q[0].map(N),q[1],shape,vol)}))}
var I=['1F3C6','2B50','26A1','1F4A5','1FA99','1F430','1F514','1F921','1F916','1F6A8','1F680','1F47B','1F44F','1F945','1F3AE','2728','1F47E','1F48E','1F3AD'];
var MAKE={
 'Victory Fanfare':function(){return notes([[[7,4],.13],[[7,4],.13],[[7,4],.13],[[12,7,4],.38],[[10,5],.2],[[12,7,4],.8]],'saw',.5)},
 'Level Up':function(){return notes([[[12],.075],[[16],.075],[[19],.075],[[24],.075],[[28],.4]],'sq',.28)},
 'Laser Zap':function(){return tone([1900],.35,'sq',.35,0,function(x){return .08+.92*(1-x)*(1-x)})},
 'Explosion':function(){return mix([noise(1.8,2.6,.06,2.4),tone([60],.9,'',.7,0,function(x){return 1-.5*x})])},
 'Coin':function(){return join([tone([988],.08,'sq',.28),tone([1319],.42,'sq',.28)])},
 'Boing':function(){return tone([180],.8,'',.7,.18,function(x){return 1+1.4*x})},
 'Doorbell':function(){return mix([tone([659,1318],1,'',.5),at(.45,tone([523,1046],1.2,'',.5))])},
 'Rimshot':function(){return mix([noise(.12,35,.4,.7),at(.17,noise(.12,35,.3,.7)),at(.42,noise(.9,6,.95,.5))])},
 'Robot Beep':function(){return join([880,1320,660,1760,990,1480].map(function(f){return join([tone([f],.07,'sq',.28),gap(.02)])}))},
 'Siren':function(){return tone([700],2,'saw',.35,0,function(x){return 1+.35*Math.sin(4*PI*x)})},
 'Rocket Launch':function(){var x=noise(2.2,.5,.15,1.6);for(var i=0;i<x.length;i++)x[i]*=Math.min(1,i/R);return x},
 'Ghost':function(){return tone([420],1.6,'',.5,.03,function(x){return 1+.5*Math.sin(PI*x)})},
 'Applause':function(){var a=[];for(var i=0;i<260;i++)a.push(at(Math.random()*1.8,noise(.05,80,.8,.22)));return mix(a)},
 'Dramatic Sting':function(){return notes([[[0,3,6],.22],[[0,3,6],.22],[[-5,-2,1],1.3]],'saw',.5)},
 'Insert Coin':function(){return notes([[[19],.06],[[24],.06],[[31],.4]],'sq',.28)},
 'Game Start':function(){return notes([[[0],.1],[[4],.1],[[7],.1],[[12],.1],[[7],.1],[[12,16],.5]],'sq',.3)},
 'Magic Sparkle':function(){return mix([24,28,31,36,40,43,48].map(function(k,i){return at(i*.07,tone([N(k)],.7-i*.05,'',.3))}))},
 'Pixel Laser':function(){return tone([300],.4,'sq',.35,0,function(x){return 1+5*Math.abs(Math.sin(3*PI*x))*(1-x)})},
 'Bonus Round':function(){return notes([[[12,16],.1],[[14,17],.1],[[16,19],.1],[[19,24],.1],[[16,19],.1],[[19,24],.45]],'sq',.3)}
};
function some(names,d){return function(){var a=[noise(d,.05,.05,.8)];for(var i=0;i<d;i++)a.push(at(i*.95,raw({make:MAKE[names[i%names.length]]})));return mix(a).slice(0,d*R)}}
function raw(s){if(!s.raw){var x=s.make(),m=1e-9,i;for(i=0;i<x.length;i++)m=Math.max(m,Math.abs(x[i]));for(i=0;i<x.length;i++)x[i]*=.75/m;s.raw=x}return s.raw}

/* Effects, in the same order as the app: backwards, pitch, speed, bass, fried, reverb. */
function resample(x,by){var o=new Float32Array(Math.max(1,Math.floor(x.length/by)));for(var i=0;i<o.length;i++){var p=i*by,a=p|0,f=p-a;o[i]=x[a]*(1-f)+(x[a+1]||0)*f}return o}
function stretch(x,longer){
  var W=1764,H=W/2,S=480,n=x.length,m=Math.round(n*longer),last=n-W,o=new Float32Array(m+W),prev=-1,c,k;
  if(n<W*2)return x;
  for(var p=0;p<m;p+=H){
    var ideal=Math.min(last,p/longer|0),next=prev+H;c=ideal;
    if(prev>=0&&next<=last){var top=-1e9,lo=Math.max(0,ideal-S),hi=Math.min(last,ideal+S);
      for(var q=lo;q<=hi;q+=4){var ab=0,bb=1e-9;for(k=0;k<H;k+=8){ab+=x[next+k]*x[q+k];bb+=x[q+k]*x[q+k]}var v=ab/Math.sqrt(bb);if(v>top){top=v;c=q}}}
    for(k=0;k<W;k++)o[p+k]+=x[c+k]*(.5-.5*Math.cos(2*PI*(k+.5)/W));
    prev=c}
  return o.slice(0,m)}
function reverb(x,w){
  var n=x.length+Math.round(1.6*R*w),wet=new Float32Array(n),i;
  [1557,1617,1491,1422].forEach(function(d){var b=new Float32Array(d),j=0;for(i=0;i<n;i++){var y=b[j];wet[i]+=y*.25;b[j]=(x[i]||0)+y*.84;j=(j+1)%d}});
  [556,341].forEach(function(d){var b=new Float32Array(d),j=0;for(i=0;i<n;i++){var y=b[j],z=wet[i];wet[i]=y-z*.5;b[j]=z+y*.5;j=(j+1)%d}});
  for(i=0;i<n;i++)wet[i]=(x[i]||0)*(1-.4*w)+wet[i]*w*.9;return wet}
function plain(f){return f.speed===100&&!f.pitch&&!f.bass&&!f.fried&&!f.reverb&&!f.back}
function cooked(s){
  var f=s.fx,c=s.trim,key=JSON.stringify([f,c]);if(plain(f)&&!c)return raw(s);if(s.key2===key)return s.done;
  var x=c?raw(s).slice(Math.round(c.a*R),Math.max(Math.round(c.a*R)+900,Math.round(c.b*R))):raw(s).slice(),r=Math.pow(2,f.pitch/12),longer=r/(f.speed/100),i;
  if(c){var fi=c.i*R,fo=c.o*R;for(i=0;i<fi&&i<x.length;i++)x[i]*=i/fi;for(i=0;i<fo&&i<x.length;i++)x[x.length-1-i]*=i/fo}
  if(f.back)x.reverse();
  if(f.pitch)x=resample(x,r);
  if(Math.abs(longer-1)>.002)x=stretch(x,longer);
  if(f.bass){var g=Math.pow(10,f.bass/20)-1,y=0,z=0;for(i=0;i<x.length;i++){y+=.02*(x[i]-y);z+=.04*(y-z);x[i]+=g*z}}
  if(f.fried){var d=1+f.fried*.4,k=Math.pow(.5,2+(100-f.fried)*.08);for(i=0;i<x.length;i++)x[i]=Math.round(Math.tanh(x[i]*d)*.75/k)*k}
  if(f.reverb)x=reverb(x,f.reverb/100);
  var m=.75;for(i=0;i<x.length;i++)m=Math.max(m,Math.abs(x[i]));for(i=0;i<x.length;i++)x[i]*=.75/m;
  s.key2=key;return s.done=x}

var ctx,out,live=[],log=[];
function play(s,me){
  if(!ctx){var A=window.AudioContext||window.webkitAudioContext;if(!A)return;ctx=new A();out=ctx.createGain();var c=ctx.createDynamicsCompressor();out.connect(c);c.connect(ctx.destination);setMe()}
  if(ctx.state==='suspended')ctx.resume();
  me=me||s.who==='Only me';
  var mine=live.filter(function(l){return l.s.id===s.id});
  if(mine.length&&s.mode!=='Overlap'){mine.forEach(cut);if(s.mode==='Toggle'){bar();return}}
  var x=cooked(s),b=ctx.createBuffer(1,x.length,R),n=ctx.createBufferSource(),g=ctx.createGain(),l={s:s,n:n,x:x,t:ctx.currentTime,end:1e9,g:s.vol/100};
  b.copyToChannel(x,0);n.buffer=b;g.gain.value=l.g;n.connect(g);g.connect(out);n.start();
  n.onended=function(){live=live.filter(function(q){return q!==l});if(!live.length)bar();mark()};
  live.push(l);log.push(l);while(live.length>S.once)cut(live[0]);log=log.filter(function(q){return q.t+q.x.length/R>ctx.currentTime-31});
  if(!s.pub){s.plays++;s.last=Date.now();if(s===sel&&$('len'))$('len').textContent=info(s)}
  bar(t(me?'Previewing {}':'Playing {} for everyone',s.name));mark()}
function cut(l){l.end=ctx.currentTime;try{l.n.stop()}catch(e){}live=live.filter(function(q){return q!==l})}
function stopAll(){live.slice().forEach(cut);bar();mark()}
function saveReplay(d){
  var now=ctx?ctx.currentTime:0,from=now-d,x=new Float32Array(d*R),any=false;
  log.forEach(function(l){var o=Math.round((l.t-from)*R),n=Math.min(l.x.length,Math.round((Math.min(l.end,now)-l.t)*R));
    for(var i=Math.max(0,-o);i<n&&i+o<x.length;i++){x[i+o]+=l.x[i]*l.g;any=true}});
  if(!any){bar(t('Play a sound first, then save the replay.'));return}
  var s=sound('Replay '+new Date().toTimeString().slice(0,8),-1,['replay']);s.make=function(){return x};s.replay=true;s.file=s.name.toLowerCase().replace(/\W+/g,'-')+'.mp3';
  sounds.push(s);view='replays';sel=s;all();bar(t('Replay saved'))}

/* ---------- What is in the app ---------- */
var id=0,HOUR=3600,T0=Date.now();
function sound(name,icon,tags,key,make){return{id:++id,name:t(name),file:name.toLowerCase().replace(/\W+/g,'-')+'.wav',make:make||MAKE[name],icon:icon,tags:tags,key:key||'',fav:false,plays:0,last:0,vol:100,who:'Everyone',mode:'Overlap',fx:fx0(),trim:null}}
function fx0(){return{speed:100,pitch:0,bass:0,fried:0,reverb:0,back:false}}
var sounds=[['Victory Fanfare',0,['win'],'Ctrl+Alt+1',41,2],['Level Up',1,['win'],'Ctrl+Alt+2',39,5],['Laser Zap',2,['game'],'Ctrl+Alt+3',22,3],['Explosion',3,['game'],'Ctrl+Alt+4',28,1],['Coin',4,['game','win'],'',18,20],['Boing',5,['funny'],'',31,4],['Doorbell',6,['funny'],'',9,26],['Rimshot',7,['funny'],'',37,2],['Robot Beep',8,['game'],'',7,50],['Siren',9,['alert'],'',12,7],['Rocket Launch',10,['game'],'',5,75],['Ghost',11,['funny'],'',14,30],['Applause',12,['win','hype'],'',26,6]].map(function(a){var s=sound(a[0],a[1],a[2],a[3]);s.plays=a[4];s.last=T0-a[5]*HOUR*1000;return s});
[0,1,7].forEach(function(i){sounds[i].fav=true});
[['Last second goal',13,['Applause','Victory Fanfare'],5],['Epic fall',3,['Boing','Explosion','Rimshot'],5]].forEach(function(r){var s=sound(r[0],r[1],['replay'],'',some(r[2],r[3]));s.replay=true;sounds.push(s)});
function B(n){n=t(n);return sounds.filter(function(s){return s.name===n})[0]}
var pages=[{name:'Hype',slots:['Victory Fanfare','Level Up','Applause','Explosion','Coin','Siren'].map(B).concat(null,null)},{name:t('Funny'),slots:['Boing','Rimshot','Doorbell','Ghost','Robot Beep','Laser Zap','Rocket Launch'].map(B).concat(null)}];
var pub=[['Dramatic Sting',18,355,81,2],['Insert Coin',4,310,88,1,0],['Game Start',14,301,85,1,0],['Magic Sparkle',15,298,74,0],['Pixel Laser',16,292,82,1,0],['Bonus Round',17,283,79,1,0],['Crowd Cheer',12,174,47,0,1,'Applause'],['Trophy Lift',0,168,44,0,1,'Victory Fanfare']].map(function(p){var s=sound(p[0],p[1],[],'',p[6]&&MAKE[p[6]]);s.pub=true;s.down=p[2];s.up=p[3];s.ago=p[4];s.from=p[5];return s});
var sets=[{name:'Retro arcade',up:88,down:310,mb:.3,ago:1},{name:'Match day',up:47,down:174,mb:.2,ago:0}].map(function(c,i){c.name=t(c.name);c.set=i;c.of=pub.filter(function(s){return s.from===i});return c});

/* Every switch, slider and choice of the pages. */
var S={others:100,me:70,hear:false,mic:true,voice:'Normal voice',nr:false,norm:true,sort:'First added',top:true,psort:'Most downloaded',ptab:'Sounds',
 wtag:'All tags',wshow:'All',theme:'midnight',hl:'Filled',label:14,wicon:34,names:true,mid:34,space:0,
 qon:true,qwho:'For everyone',qclose:true,qnum:true,qfreeze:true,qfirst:'Favourites',qact:true,qtags:true,qfile:false,qinc:true,qpos:'Top',qsize:'M',qn:7,qop:95,
 vhold:false,set:'Audio',auto:false,micv:100,nrs:100,studio:false,sts:80,test:false,lufs:-16,once:8,ptt:false,ptth:300,
 rkeep:true,r1:5,r2on:true,r2:30,rfrom:'Windows default output (what you hear)',rmic:false,mp3:'192 kbps',look:'Dark',boot:false,notes:true};
var K={stop:'Ctrl+Alt+S',mic:'Ctrl+Alt+M',r1:'Ctrl+Alt+R',r2:'Ctrl+Alt+T',qs:'Ctrl+Space',open:'Mouse3',prev:'Mouse1',next:'Mouse2'};
var view='all',sel=sounds[0],query='',pq='',wq='',page=0,aim=-1,tab='Playing',qs='',qi=0,ticks=[],sharing=false,openSet=-1,keysOpen=false,lookOpen=true,editing=false,adding=false,grab='',removed=null,trim=null,hits=[];

/* ---------- Drawing ---------- */
function low(s){return s.toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g,'')}
function h(s){return String(s).replace(/[&<>"]/g,function(c){return{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]})}
function ic(s,c){return s.icon<0?'<i class="ic re '+(c||'')+'" aria-hidden="true"><svg viewBox="0 0 30 30"><circle cx="15" cy="15" r="13" fill="none" stroke="#4f9dff" stroke-width="3"/><path d="M11.5 8.5v13L22 15z" fill="#4f9dff"/></svg></i>':'<i class="ic '+(c||'')+'" style="--i:'+s.icon+'" aria-hidden="true"></i>'}
function svg(d,f){return '<svg viewBox="0 0 24 24" aria-hidden="true" fill="'+(f?'currentColor':'none')+'" stroke="currentColor" stroke-width="'+(f?0:1.8)+'" stroke-linejoin="round" stroke-linecap="round">'+d+'</svg>'}
var STAR='<path d="m12 2.800 2.900 5.900 6.500.900-4.700 4.600 1.100 6.500L12 17.600l-5.800 3.100 1.100-6.500L2.600 9.600l6.500-.900z"/>',G={
 play:svg('<path d="M6 3.500v17L20 12z"/>',1),phones:svg('<path d="M4 16v-4a8 8 0 0 1 16 0v4"/><rect x="3.500" y="14" width="3.500" height="6.500" rx="1.500"/><rect x="17" y="14" width="3.500" height="6.500" rx="1.500"/>'),
 globe:svg('<circle cx="12" cy="12" r="9"/><path d="M3.500 9h17M3.500 15h17M12 3c-5 5-5 13 0 18M12 3c5 5 5 13 0 18"/>'),lock:svg('<rect x="5" y="10.500" width="14" height="10" rx="1.500"/><path d="M8 10.500V7a4 4 0 0 1 8 0v3.500"/>'),pc:svg('<rect x="3" y="4" width="18" height="12.500" rx="1.500"/><path d="M12 16.500V20M8 20h8"/>'),
 wheel:svg('<circle cx="12" cy="12" r="9.500"/><circle cx="12" cy="12" r="3.500"/><path d="M12 2.500v6M12 15.500v6M3.800 7.200 9 10.200M15 13.800l5.200 3M3.800 16.800 9 13.800M15 10.200l5.200-3"/>'),find:svg('<circle cx="10.500" cy="10.500" r="7.500"/><path d="m16 16 5.500 5.500"/>'),
 keys:svg('<rect x="2" y="6" width="20" height="12.500" rx="2.500"/><path d="M6 10h.01M9 10h.01M12 10h.01M15 10h.01M18 10h.01M7.500 14.500h9"/>'),tune:svg('<path d="M2.500 6h19M2.500 12h19M2.500 18h19"/><g fill="currentColor"><circle cx="15.500" cy="6" r="2"/><circle cx="8" cy="12" r="2"/><circle cx="13" cy="18" r="2"/></g>'),
 up:svg('<path d="M12 6 3 17h18z"/>',1),stop:svg('<circle cx="12" cy="12" r="10"/><rect x="8" y="8" width="8" height="8" rx="1" fill="currentColor"/>'),last:svg('<circle cx="12" cy="12" r="10"/><path d="M9.500 7.500v9l7-4.500z" fill="currentColor"/>'),
 pen:svg('<path d="M4 20l1-4.500L16 4.500 19.500 8 8.500 19z"/>',1),bin:svg('<path d="M4 6.500h16M9 6V3.500h6V6M6 6.500l1 14h10l1-14M10 10v7M14 10v7"/>'),flag:svg('<path d="M5 21V4h14l-3 5 3 5H5"/>')};
function num(n,k){return '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10" fill="none" stroke="currentColor" stroke-width="2"/><text x="12" y="15.500" text-anchor="middle" font-size="10" font-weight="700" fill="#fff">'+n+'</text></svg>'}

/* Small parts used on every page. */
function btn(a,label,k,c,x){return '<button class="b '+(c||'')+'" data-a="'+a+'" data-k="'+(k||a)+'"'+(x||'')+'>'+label+'</button>'}
function need(label,k,c){return btn('need',label,k,c)}
function seg(key,a,c){return a.map(function(x){return '<button class="sg '+(c||'')+'" data-a="set" data-v="'+x+'" data-o="'+key+'" data-k="'+key+x+'" aria-pressed="'+(S[key]===x)+'">'+t(x)+'</button>'}).join('')}
function sw(key,label,off){return '<button class="pill" role="switch" aria-checked="'+S[key]+'" data-a="flip" data-o="'+key+'" data-k="'+key+'"'+(off?' disabled':'')+'><span>'+t(label)+'</span><i></i></button>'}
function ck(key,label,off){return '<label class="ck"><input type="checkbox" data-o="'+key+'" data-k="'+key+'"'+(S[key]?' checked':'')+(off?' disabled':'')+'>'+t(label)+'</label>'}
function pos(v,a,b){return ' min="'+a+'" max="'+b+'" value="'+v+'" style="--p:'+(v-a)/(b-a)+'"'}
function sl(key,label,a,b,unit,off,step){return '<span class="sl'+(off?' off':'')+'"><input type="range" aria-label="'+h(t(label))+'" data-o="'+key+'" data-k="'+key+'" data-u="'+unit+'"'+pos(S[key],a,b)+(step?' step="'+step+'"':'')+(off?' disabled':'')+'><output>'+shown(key,S[key],unit)+'</output></span>'}
function shown(key,v,u){return key==='lufs'?(+v).toFixed(1)+u:v+u}
function dd(key,a,w){return '<button class="dd" data-a="drop" data-o="'+key+'" data-l="'+h(a.join('|'))+'" data-k="'+key+'" aria-haspopup="true" style="width:'+w+'px"><span>'+t(S[key])+'</span></button>'}
function hk(k,v,label){var g=grab===k;return '<span class="hk'+(g?' on':'')+'"><button data-a="grab" data-v="'+k+'" data-k="hk'+k+'" aria-label="'+h(label+': '+(v||t('Set...')))+'">'+(g?t('Press a key... (Esc cancels)'):v?'<kbd>'+v+'</kbd>':'<em>'+t('Set...')+'</em>')+'</button>'+(v&&!g?'<button class="x" data-a="unkey" data-v="'+k+'" data-k="ux'+k+'" aria-label="'+h(t('Remove hotkey')+': '+label)+'">✕</button>':'')+'</span>'}
function mouse(k){return '<button class="b" data-a="mouse" data-v="'+k+'" data-k="ms'+k+'" aria-haspopup="true">'+t('Mouse...')+'</button>'}
function box(on,a,k,label,x){return '<button class="cb" role="checkbox" aria-checked="'+on+'" data-a="'+a+'" data-k="'+k+'" aria-label="'+h(label)+'"'+(x||'')+'></button>'}
function field(k,v,ph,c){return '<input type="text" class="in '+(c||'')+'" data-k="'+k+'" value="'+h(v)+'" placeholder="'+h(t(ph))+'" aria-label="'+h(t(ph))+'" autocomplete="off" spellcheck="false">'}
function ago(ms){var m=(Date.now()-ms)/6e4;return m<1?t('just now'):m<60?t('{} min ago',Math.floor(m)):m<1440?t('{} h ago',Math.floor(m/60)):m<2880?t('yesterday'):t('{} days ago',Math.floor(m/1440))}
function days(d){return d?d===1?t('yesterday'):t('{} days ago',d):t('today')}
function tagEl(x){return '<span class="tag '+x+'">'+h(t(x))+'</span>'}

var LISTS={all:'All sounds',fav:'Favourites',recent:'Recently played',most:'Most played',replays:'Replays',private:'My private links',mine:'My public sounds'};
function isList(){return LISTS[view]||view.slice(0,4)==='tag:'}
function list(){
  var q=low(query),l=sounds.filter(function(s){return view==='replays'?s.replay:view==='fav'?s.fav:view==='recent'?s.last:view==='most'?s.plays:view.slice(0,4)==='tag:'?s.tags.indexOf(view.slice(4))>=0:view==='all'});
  if(view==='replays')l=l.slice().reverse();
  else if(view==='recent')l=l.slice().sort(function(a,b){return b.last-a.last});
  else if(view==='most')l=l.slice().sort(function(a,b){return b.plays-a.plays});
  else{var o=S.sort,n=function(a,b){return a.name.localeCompare(b.name)},f={'Last added':function(a,b){return sounds.indexOf(b)-sounds.indexOf(a)},Name:n,Tag:function(a,b){return !a.tags.length-!b.tags.length||t(a.tags[0]||'').localeCompare(t(b.tags[0]||''))||n(a,b)},'Most played':function(a,b){return b.plays-a.plays},'Recently played':function(a,b){return b.last-a.last},Length:function(a,b){return cooked(a).length-cooked(b).length}}[o];
    l=l.slice();if(f)l.sort(f);if(S.top)l=l.filter(function(s){return s.fav}).concat(l.filter(function(s){return!s.fav}))}
  return q?l.filter(function(s){return low(s.name+' '+s.tags.map(function(x){return t(x)}).join(' ')).indexOf(q)>=0}):l}
function nav(v,label,n,icon,c){return '<button data-a="go" data-v="'+h(v)+'" data-k="nav'+h(v)+'" class="'+(c||'')+'"'+(view===v?' aria-current="page"':'')+'>'+(icon||'')+'<span>'+label+'</span>'+(n===undefined?'':'<small>'+n+'</small>')+'</button>'}
function tagsUsed(){var o={};sounds.forEach(function(s){s.tags.forEach(function(x){if(x!=='replay')o[x]=(o[x]||0)+1})});return o}
function side(){
  var n=function(f){return sounds.filter(f).length},u=tagsUsed();
  $('side').innerHTML='<div class="brand"><svg viewBox="0 0 112 112" aria-hidden="true"><g fill="none" stroke="#5f79ff"><circle cx="56" cy="56" r="50" stroke-width="8"/><circle cx="56" cy="56" r="30" stroke-width="7"/></g><circle cx="56" cy="56" r="11" fill="#5f79ff"/></svg>Echo Ring</div>'+
  '<div class="grp"><b>'+t('On this PC')+'</b>'+nav('all',t('All sounds'),sounds.length)+nav('fav',t('Favourites'),n(function(s){return s.fav}))+nav('recent',t('Recently played'),n(function(s){return s.last}),'','big')+nav('most',t('Most played'),n(function(s){return s.plays}),'','big')+nav('replays',t('Replays'),n(function(s){return s.replay}))+'</div>'+
  '<div class="grp big tl"><b>'+t('Tags')+'</b><div id="d-tags">'+Object.keys(u).sort(function(a,b){return t(a).localeCompare(t(b))}).map(function(x){return nav('tag:'+x,tagEl(x),u[x])}).join('')+'</div></div>'+
  '<div class="grp"><b>'+t('Online')+'</b>'+nav('private',t('My private links'),0,'<i class="lk">'+G.lock+'</i>','big')+nav('mine',t('My public'),0,'<i class="gl">'+G.globe+'</i>','big')+nav('browse',t('Browse public'),undefined,'<i class="gl">'+G.globe+'</i>')+'</div>'+
  '<div class="grp box">'+nav('wheel',t('Wheel'),undefined,G.wheel)+nav('search',t('Quick Search'),undefined,G.find)+nav('keys',t('Shortcuts'),undefined,G.keys)+nav('settings',t('Settings'),undefined,G.tune)+'</div><p id="d-say" role="status">'+t('All changes saved')+'</p>'}
function star(s,k){return '<button class="sq st" data-a="fav" data-k="'+k+s.id+'" data-s="'+s.id+'" aria-pressed="'+s.fav+'" aria-label="'+h(t('Favourite')+': '+s.name)+'">'+svg(STAR,s.fav)+'</button>'}
function rows(){
  var l=list(),e=$('rows');if(!e)return;
  ticks=ticks.filter(function(s){return sounds.indexOf(s)>=0});
  var every=l.length&&l.every(function(s){return ticks.indexOf(s)>=0});
  $('pick').innerHTML=l.length?box(every,'every','every',t('Select all {}',l.length))+'<span>'+t('Select all {}',l.length)+'</span>':'';
  e.innerHTML=l.map(function(s){return '<li'+(s===sel?' class="on"':'')+' data-s="'+s.id+'">'+box(ticks.indexOf(s)>=0,'tick','c'+s.id,s.name)+'<button class="pl" data-a="play" data-k="p'+s.id+'" aria-label="'+h(t('Play for everyone')+': '+s.name)+'">'+G.play+'</button>'+
    '<button class="nm" data-a="pick" data-k="n'+s.id+'" aria-pressed="'+(s===sel)+'">'+ic(s)+'<span>'+h(s.name)+'</span></button>'+(view==='replays'?'<button class="sq" data-a="del" data-k="d'+s.id+'" aria-label="'+h(t('Remove')+': '+s.name)+'">'+G.bin+'</button>':'<span class="tg">'+s.tags.map(tagEl).join('')+'</span>'+(s.key?'<span class="ky">'+s.key+'</span>':''))+
    '<button class="sq ph" data-a="hear" data-k="h'+s.id+'" aria-label="'+h(t('Preview in your headphones only')+': '+s.name)+'">'+G.phones+'</button>'+star(s,'f')+'</li>'}).join('')||'<li class="none">'+t(view==='fav'&&!query?'No favourites yet: click the star on a sound.':'No sound matches.')+'</li>';
  var p=$('share'),n=ticks.length;p.hidden=!(sharing||n);
  p.innerHTML='<div><b>'+(n>1?t('{} sounds selected',n):n?t('1 sound selected'):t('Tick the sounds to share'))+'</b><button data-a="unshare" data-k="unshare">'+t('Close')+'</button></div>'+[['Save as file','Stays on your PC',G.pc,'f'],['Private link','Online, locked',G.lock,'l'],['Publish','Online, open',G.globe,'g']].map(function(x){return '<button class="'+x[3]+'" data-a="need" data-k="sh'+x[3]+'"'+(n?'':' disabled')+'>'+x[2]+'<span><b>'+t(x[0])+'</b><small>'+t(x[1])+'</small></span></button>'}).join('');mark()}
function head(h3,p){return '<h3>'+h3+'</h3>'+(p?'<p class="sub">'+p+'</p>':'')}
function main(){
  var m=$('main'),L=isList();m.className=L?'m-list':'m-page m-'+view;
  if(L){
    var tl=view.slice(0,4)==='tag:'?h(t(view.slice(4))):t(LISTS[view]),none=view==='private'?'You have no private links. Tick sounds in All sounds, then click Private link.':view==='mine'?'You have published nothing. Tick sounds in All sounds, then click Publish.':'',free=view!=='recent'&&view!=='most'&&view!=='replays';
    m.innerHTML='<div class="lst"><div class="hd"><h3>'+tl+'</h3>'+field('q',query,'Search name or tag')+btn('share',t('Share'),'share','w')+'<button class="b blue w" data-a="add0" data-k="add0" aria-haspopup="true">'+t('Add sounds')+'</button></div>'+
     (view==='replays'?'<div class="acts">'+btn('save',t('Save last {} s',S.r1),'s5','blue',' data-v="r1"')+btn('save',t('Save last {} s',S.r2),'s30','',' data-v="r2"')+btn('rset',t('Replay settings'))+need(t('Open folder'),'ofold')+'</div>':'')+
     (none?'<p class="sub pad">'+t(none)+'</p>':'<div class="srt"><span id="d-pick"></span>'+(free?'<span class="r">'+t('Sort by')+'</span><button class="dd" style="width:160px" data-a="sort" data-k="sort" aria-haspopup="true"><span>'+t(S.sort)+'</span></button>':'')+'</div><ul id="d-rows"></ul><div id="d-share"></div>')+'</div><div class="det" id="d-det"></div>';
    rows();det()}
  else m.innerHTML={browse:browse,wheel:wheel,search:search,keys:shortcuts,settings:settings}[view]();
  if(view==='browse')found2();if(view==='wheel'){aim=-1;wlist()}if(view==='search')found()}

function browse(){return head(t('Browse public'),t('Example sounds and numbers.'))+'<div class="line"><span class="two">'+seg('ptab',['Sounds','Collections'])+'</span><span class="r">'+t('Sort by')+' '+dd('psort',['Most downloaded','Most upvoted','Newest'],180)+'</span></div><div class="line">'+field('pq',pq,S.ptab==='Sounds'?'Search public sounds':'Search collections, or the sounds in them','wide')+btn('main',t('Refresh'),'refr','w')+'</div><ul class="pub" id="d-pub"></ul>'}
function vote(s,k){return '<button class="vote" data-a="vote" data-k="'+k+'" aria-pressed="'+!!s.my+'" aria-label="'+h(t('Upvote')+': '+s.name+', '+s.up)+'">'+G.up+'<b>'+s.up+'</b></button>'}
function pubRow(s){return '<li data-s="'+s.id+'">'+vote(s,'v'+s.id)+ic(s)+'<div><b>'+h(s.name)+'</b><small>'+[t('{} downloads',s.down),days(s.ago)].concat(s.from===undefined?[]:t('From {}',sets[s.from].name)).join('  ·  ')+'</small></div>'+btn('hear',t('Listen'),'l'+s.id,'w',' aria-label="'+h(t('Listen')+': '+s.name)+'"')+btn('add',t(s.got?'Added':'Add'),'a'+s.id,'blue w',(s.got?' disabled':'')+' aria-label="'+h(t(s.got?'Added':'Add')+': '+s.name)+'"')+'<button class="sq" data-a="need" data-k="fl'+s.id+'" aria-label="'+h(t('Report these sounds')+': '+s.name)+'">'+G.flag+'</button></li>'}
function found2(){
  var q=low(pq),by={Newest:function(a,b){return a.ago-b.ago},'Most upvoted':function(a,b){return b.up-a.up},'Most downloaded':function(a,b){return b.down-a.down}}[S.psort];
  $('pub').innerHTML=(S.ptab==='Sounds'?pub.filter(function(s){return low(s.name).indexOf(q)>=0}).sort(by).map(pubRow):sets.filter(function(c){return low(c.name+' '+c.of.map(function(s){return s.name}).join(' ')).indexOf(q)>=0}).sort(by).map(function(c){return '<li class="set" data-c="'+c.set+'">'+vote(c,'cv'+c.set)+'<div><b>'+h(c.name)+'</b><p>'+c.of.map(function(s){return ic(s)+h(s.name)}).join('')+'</p><small>'+[t('{} sounds',c.of.length),t('{} downloads',c.down),String(c.mb).replace('.',T.Add?',':'.')+' '+t('MB'),days(c.ago)].join('  ·  ')+'</small></div>'+btn('openset',t(openSet===c.set?'Close':'Open'),'os'+c.set,'w')+'</li>'+(openSet===c.set?c.of.map(pubRow).join(''):'')})).join('')||'<li class="none">'+t('No sound matches.')+'</li>';mark()}

/* The wheel page */
var TH={midnight:['#111318','#1b1e27','#ffffff22','#fff',.5,'Midnight'],glass:['#3a4540cc','#1c2422e6','#ffffff32','#fff',.62,'Glass'],neon:['#040408','#000','#ffffff14','#ebf0ff',1,'Neon'],light:['#f4f5f8','#e8ebf1','#0000001e','#1c1e24',.7,'Light'],retro:['#24180e','#181008','#ffbe5a2d','#ffc46e',.65,'Retro'],candy:['#3c164a','#280e34','#ffa0dc3c','#ffebfa',.7,'Candy']};
function sector(i,n,r0,r1,gap){var w=2*PI/n,p=function(r,x){return (r*Math.sin(x)).toFixed(1)+' '+(-r*Math.cos(x)).toFixed(1)},g=gap/2,a=(i-.5)*w,b=a+w,o=g/r1,q=g/r0;return 'M'+p(r0,a+q)+'L'+p(r1,a+o)+'A'+r1+' '+r1+' 0 0 1 '+p(r1,b-o)+'L'+p(r0,b-q)+'A'+r0+' '+r0+' 0 0 0 '+p(r0,a+q)+'z'}
function look(){var c=TH[S.theme];return '--wb:'+c[0]+';--wm:'+c[1]+';--wl:'+c[2]+';--wt:'+c[3]+';--wr:'+c[4]}
function rr(){return 187*S.mid/100*1.02}
function wheel(){
  var P=pages[page],n=P.slots.length,free=P.slots.indexOf(null),left=P.slots.filter(function(s){return!s}).length,r=rr(),mid=(r+187)/2/380*100+.2;
  return head(t('Wheel'),t('Click a sound to add it. Greyed sounds are already on a wheel, and the label says which one.'))+
   '<div class="card thin"><button class="fold" data-a="fold" data-v="keys" data-k="fkeys" aria-expanded="'+keysOpen+'"><span>'+t('Wheel keys: hold')+' <b>'+(K.open||'-')+'</b>, '+t('previous page')+' <b>'+(K.prev||'-')+'</b>, '+t('next page')+' <b>'+(K.next||'-')+'</b></span></button>'+(keysOpen?'<div class="in1">'+wkeys()+'</div>':'')+'</div>'+
   '<div class="acts pg">'+pages.map(function(p,i){return '<button class="b'+(i===page?' blue':' flat')+'" data-a="page" data-v="'+i+'" data-k="pg'+i+'" aria-pressed="'+(i===page)+'">'+h(p.name)+' <small>'+p.slots.filter(Boolean).length+'/'+p.slots.length+'</small></button>'}).join('')+(pages.length<10?btn('newpage',t('+ New page')):'')+btn('editpage',t('Edit page'),'editpage',editing?'blue':'')+need(t('Share this page'),'spage')+'</div>'+
   (editing?'<div class="acts ed"><label>'+t('Name')+' '+field('pname',P.name,'Name')+'</label><span>'+t('Open straight on this page with')+'</span>'+hk('pg'+page,P.key,P.name)+btn('move','◀','mvl','',' data-v="-1" aria-label="'+h(t('previous page'))+'"'+(page?'':' disabled'))+btn('move','▶','mvr','',' data-v="1" aria-label="'+h(t('next page'))+'"'+(page<pages.length-1?'':' disabled'))+btn('delpage',t('Delete page'),'delpage','',pages.length>1?'':' disabled')+'</div>':'')+
   '<div class="wl"><div><p class="sub">'+(left>1?t('The next sound goes in the dashed slot. {} free slots.',left):left?t('The next sound goes in the dashed slot. 1 free slot.'):t('This page is full. Take a sound off to make room.'))+'</p><div class="wheel hl-'+S.hl+'" id="d-wheel" style="'+look()+'"><svg viewBox="-190 -190 380 380" aria-hidden="true">'+P.slots.map(function(s,i){return '<path d="'+sector(i,n,r,187,S.space)+'" data-i="'+i+'"/>'}).join('')+(free<0?'':'<path class="next" d="'+sector(free,n,r+4,182,8)+'" data-i="'+free+'"/>')+'<circle r="'+r+'" class="mid"/><circle r="187" class="rim"/></svg><b class="pn">'+h(P.name)+'</b>'+
   P.slots.map(function(s,i){var a=i*2*PI/n,x=50+mid*Math.sin(a),y=50-mid*Math.cos(a);return s?'<button data-a="slot" data-v="'+i+'" data-k="w'+i+'" aria-label="'+h(s.name)+'" style="left:'+x+'%;top:'+y+'%;--z:'+S.wicon*.8+'px;font-size:'+S.label*.93+'px">'+ic(s)+(S.names?'<span>'+h(s.name)+'</span>':'')+'</button>':'<span class="plus" style="left:'+x+'%;top:'+y+'%">+</span>'}).join('')+'</div>'+
   '<p class="sub c">'+t('Aim at a slot and release to play it.')+'</p></div><div class="wr"><div class="line">'+field('wq',wq,'Search name or tag','wide')+dd('wtag',['All tags'].concat(Object.keys(tagsUsed())),126)+'</div><div class="acts ch" id="d-chips"></div><div class="wc"><p id="d-wh"></p><ul id="d-wl"></ul></div></div></div>'+
   '<button class="fold lf" data-a="fold" data-v="look" data-k="flook" aria-expanded="'+lookOpen+'">'+t('Look and feel')+'</button>'+(lookOpen?'<div class="in1"><p>'+t('Theme')+'</p><div class="ths">'+Object.keys(TH).map(function(k){var c=TH[k];return '<button data-a="set" data-o="theme" data-v="'+k+'" data-k="th'+k+'" aria-pressed="'+(S.theme===k)+'"><svg viewBox="-30 -30 60 60" aria-hidden="true"><circle r="28" fill="'+c[0]+'" stroke="#4f9dff" stroke-opacity="'+c[4]+'" stroke-width="1.500"/><path d="'+sector(0,8,12,27,0)+'" fill="#4f9dff" opacity=".8"/><circle r="11" fill="'+c[1]+'"/></svg>'+t(c[5])+'</button>'}).join('')+'</div>'+
   '<div class="tb"><span>'+t('Highlight')+'</span><span class="fl">'+seg('hl',['Filled','Outline','Glow'],'bare')+'</span><span>'+t('Label size')+'</span>'+sl('label','Label size',10,22,' px')+'<span>'+t('Icon size')+'</span>'+sl('wicon','Icon size',16,60,' px')+'<span></span>'+ck('names','Show names under the icons')+'<span>'+t('Centre size')+'</span>'+sl('mid','Centre size',20,54,' %')+'<span>'+t('Space between slots')+'</span>'+sl('space','Space between slots',0,16,' px')+'</div></div>':'')}
function wkeys(){return '<div class="kb">'+[['open','Hold to open the wheel'],['prev','Previous page (while open)'],['next','Next page (while open)']].map(function(x){return '<span>'+t(x[1])+'</span><span class="fl">'+hk(x[0],K[x[0]],t(x[1]))+mouse(x[0])+'</span>'}).join('')+'</div><p class="sm">'+t('The mouse wheel also turns the pages. These keys and the wheel key are hidden from the game.')+'</p>'}
function on(s){return pages.filter(function(p){return p.slots.indexOf(s)>=0})}
function wlist(){
  var q=low(wq),P=pages[page],full=P.slots.indexOf(null)<0,base=sounds.filter(function(s){return(S.wtag==='All tags'||s.tags.indexOf(S.wtag)>=0)&&low(s.name+' '+s.tags.map(function(x){return t(x)}).join(' ')).indexOf(q)>=0}).sort(function(a,b){return a.name.localeCompare(b.name)}),off=base.filter(function(s){return!on(s).length}),yes=base.filter(function(s){return on(s).length}),l=S.wshow==='All'?base:S.wshow==='On a wheel'?yes:off;
  $('chips').innerHTML=[['All',base],['Not on a wheel',off],['On a wheel',yes]].map(function(x){return '<button data-a="chip" data-v="'+x[0]+'" data-k="ch'+x[0]+'" aria-pressed="'+(S.wshow===x[0])+'">'+t(x[0])+' <small>'+x[1].length+'</small></button>'}).join('');
  $('wh').innerHTML='<b>'+t(S.wshow==='All'?'All sounds, A to Z':S.wshow==='On a wheel'?'On a wheel':'Not on a wheel yet')+'</b><small>'+l.length+'</small>';
  $('wl').innerHTML=l.map(function(s){var here=P.slots.indexOf(s)>=0,w=on(s);return '<li data-s="'+s.id+'"'+(w.length?' class="gr"':'')+'>'+ic(s)+'<span>'+h(s.name)+'</span>'+(here?'<button class="lb on" data-a="off" data-k="o'+s.id+'" aria-label="'+h(t('Remove')+': '+s.name)+'">'+t('On this page')+'</button>':(w.length?'<button class="lb" data-a="page" data-v="'+pages.indexOf(w[0])+'" data-k="q'+s.id+'">'+h(w[0].name)+'</button>':'')+'<button class="lb pls" data-a="put" data-k="o'+s.id+'"'+(full?' disabled':'')+' aria-label="'+h(t('Add to wheel')+': '+s.name)+'">+</button>')+'</li>'}).join('')||'<li class="none">'+t('No sound matches.')+'</li>'}

/* Quick Search, Shortcuts and Settings */
function search(){return head(t('Quick Search'),t('Press the key in game, type a few letters, and play any sound without leaving the game.'))+
  '<div class="card">'+sw('qon','Quick Search on')+'<div class="fl"><span>'+t('Open with')+'</span>'+hk('qs',K.qs,t('Quick Search'))+mouse('qs')+'</div><p class="sm">'+t('Press it again, Esc or a right click to close. While the box is open, your keys and the mouse wheel go to it, not to the game.')+'</p></div>'+
  '<div class="qg"><div><div class="card"><p>'+t('When I press Enter, play')+'</p><div class="fl two">'+seg('qwho',['For everyone','Only me'])+'</div><p class="sm">'+t('Shift+Enter does the other one.')+'</p>'+sw('qclose','Close after playing')+'<br>'+sw('qnum','Keys 1-9 play a result')+'<br>'+sw('qfreeze','Freeze the mouse while open')+'</div>'+
  '<div class="card"><p>'+t('Before typing, show')+'</p><div class="fl">'+seg('qfirst',['Favourites','Recently played','Most played'])+'</div>'+sw('qact','Actions first (Last replay, Save replay, Stop all)')+'<p>'+t('Search in')+'</p><div class="fl"><button class="pill" role="switch" aria-checked="true" disabled><span>'+t('Names')+'</span><i></i></button>'+sw('qtags','Tags')+sw('qfile','File names')+'</div>'+sw('qinc','Include actions (Stop all, Save replay, Random...)')+'</div>'+
  '<div class="card"><p>'+t('Look')+'</p><p class="sm">'+t('Colours follow the wheel theme.')+'</p><div class="fl"><span>'+t('Position')+'</span>'+seg('qpos',['Top','Centre'])+'</div><div class="fl"><span>'+t('Size')+'</span>'+seg('qsize',['S','M','L'])+'</div><div class="tb"><span>'+t('Results shown')+'</span>'+sl('qn','Results shown',3,9,'')+'<span>'+t('Opacity')+'</span>'+sl('qop','Opacity',50,100,' %')+'</div></div></div>'+
  '<div class="pv"><p>'+(FRENCH?'Aperçu':'Preview')+'</p><div class="scene" style="align-items:'+(S.qpos==='Top'?'start':'center')+'"><div class="qs z'+S.qsize+'" style="'+look()+';--qo:'+S.qop+'%"><div class="qi">'+G.find+'<input data-k="qs" type="text" role="combobox" aria-expanded="true" aria-controls="d-res" aria-autocomplete="list" autocomplete="off" autocapitalize="off" spellcheck="false" value="'+h(qs)+'" placeholder="'+h(t('Search a sound...'))+'" aria-label="'+h(t('Search a sound...'))+'"><small id="d-qc"></small></div><ul id="d-res" role="listbox" aria-label="'+h(t('Quick Search'))+'"></ul><p>↑↓ '+t('move')+'&ensp; '+t('Enter')+' '+t(S.qwho==='Only me'?'only me':'for everyone')+(S.qnum?'&ensp; 1-9':'')+'</p></div></div><p class="sm">'+t('Type in this box to try it.')+'</p></div></div>'}
function keyRows(a){return '<div class="kb">'+a.map(function(x){return '<span>'+x[1]+'</span><span class="fl">'+hk(x[0],x[2],x[1])+(x[3]?mouse(x[0]):'')+'</span>'}).join('')+'</div>'}
function shortcuts(){
  var c=function(n,x){return '<section class="card kc"><h4>'+t(n)+'</h4>'+x+'</section>'},k=function(id,n,m){return[id,t(n),K[id],m]};
  return head(t('Shortcuts'),t('Every key Echo Ring listens to. Click one, then press the new key or mouse button.'))+
   c('Everywhere',keyRows([k('stop','Stop all sounds'),k('mic','Mute / unmute mic'),k('r1','Save replay'),k('r2','Save long replay'),k('qs','Quick Search',1)]))+
   c('Live voices',keyRows(VOICES.slice(1).map(function(v){return k('v'+v,v)}))+ck('vhold','Only while I hold the key'))+c('Wheel',wkeys())+
   c('Open the wheel straight on a page',keyRows(pages.map(function(p,i){return['pg'+i,h(p.name),p.key]})))+
   c('Sounds','<p class="sm">'+t('To give another sound a shortcut, click it in All sounds.')+'</p>'+keyRows(sounds.filter(function(s){return s.key}).sort(function(a,b){return a.name.localeCompare(b.name)}).map(function(s){return['s'+s.id,h(s.name),s.key]})))}
var VOICES=['Normal voice','Robot voice','Radio voice','Deep voice','High voice','Echo voice'];
function settings(){
  var a=S.set,o='<h3>'+t('Settings')+'</h3><div class="fl st3">'+seg('set',['Audio','Replays','General'])+'</div>',r=function(n,x){return '<span>'+t(n)+'</span>'+x};
  if(a==='Audio')return o+'<div class="card lv"><p>'+t('Live levels')+'</p><div><span>'+t('Your microphone')+'</span><i></i><em>'+t('not available')+'</em></div><div><span>'+t('What others hear (virtual mic)')+'</span><i></i><em>'+t('not available')+'</em>'+sw('test','Test hearing output')+'</div><p class="sm">'+t('Your voice plus the sounds, as sent to Discord or the game.')+'</p></div>'+
   '<p class="t">'+t('Your voice')+'</p><div class="tb">'+r('Automatic level',ck('auto','Keep my voice as loud as my sounds, even with a quiet mic'))+r('Microphone',sl('micv','Microphone',0,200,' %'))+r('Noise reduction',ck('nr','Remove background noise from my mic'))+r('Noise reduction strength',sl('nrs','Noise reduction strength',0,100,' %',!S.nr))+r('Studio voice',ck('studio','Make my voice fuller and clearer'))+r('Studio voice strength',sl('sts','Studio voice strength',0,100,' %',!S.studio))+'</div>'+
   '<p class="t">'+t('Devices')+'</p><div class="tb dv">'+[['Your microphone','No microphone'],['Virtual mic output','none (not connected)'],['Your headphones',"Don't play sounds to me"]].map(function(x){return r(x[0],'<button class="dd" data-a="need" data-k="dv'+x[0]+'" style="width:380px"><span>'+t(x[1])+'</span></button>')}).join('')+'</div><div class="acts">'+need(t('Refresh device list'),'rdl')+need(t('Check Discord'),'cdi')+'</div>'+
   '<p class="t">'+t('Sounds')+'</p><div class="tb">'+r('Sounds into the virtual mic',sl('others','Sounds into the virtual mic',0,200,' %'))+r('Sounds in your headphones',sl('me','Sounds in your headphones',0,200,' %'))+r('Same loudness for every sound',ck('norm','Normalise all sounds'))+r('Loudness target',sl('lufs','Loudness target',-30,-6,' LUFS',!S.norm,.5))+r('Sounds at once',sl('once','Sounds at once',1,32,''))+'</div>'+
   '<p class="t">'+t('Push-to-talk')+'</p>'+ck('ptt','Hold my push-to-talk key while a sound plays into the virtual mic')+'<div class="tb'+(S.ptt?'':' dim')+'">'+r("Game's push-to-talk key",hk('ptt',K.ptt,t("Game's push-to-talk key")))+r('Keep holding after the sound',sl('ptth','Keep holding after the sound',0,1500,' ms',!S.ptt,50))+'</div><p class="sm">'+t("Only needed for games that use push-to-talk. Discord with voice activity doesn't need it.")+'</p>';
  if(a==='Replays')return o+'<div class="gap">'+ck('rkeep','Keep the last seconds of what the PC plays, ready to save')+'</div><div class="tb">'+r('Save replay','<span class="fl"><kbd>'+(K.r1||'-')+'</kbd>'+btn('tokeys',t('Change in Shortcuts'),'tk1')+'</span>')+r('Length',sl('r1','Length',1,30,' s'))+'<span></span>'+ck('r2on','Second length, with its own key')+r('Save long replay','<span class="fl"><kbd>'+(K.r2||'-')+'</kbd>'+btn('tokeys',t('Change in Shortcuts'),'tk2')+'</span>')+r('Long length',sl('r2','Long length',5,30,' s'))+r('Record from','<button class="dd" data-a="need" data-k="rfrom" style="width:380px"><span>'+t(S.rfrom)+'</span></button>')+'<span></span>'+ck('rmic','Include my microphone')+r('MP3 quality',dd('mp3',['128 kbps','192 kbps','256 kbps','320 kbps'],110))+r('Folder','<span class="fl"><span class="in ro">Replays</span>'+need(t('Browse...'),'bro')+'</span>')+'</div>';
  return o+'<div class="fl gap"><span>'+t('Look:')+'</span>'+seg('look',['Same as Windows','Light','Dark'])+'</div><div class="gen">'+ck('boot','Start Echo Ring with Windows (in the tray)')+ck('notes','Show small notifications (replay saved, live voice)')+'<div class="fl"><span>'+t('Language:')+'</span><button class="dd" style="width:100px" data-a="lang" data-k="lang" aria-haspopup="true"><span>'+(FRENCH?'Français':'English')+'</span></button></div><p class="sm">'+t('Closing this window keeps Echo Ring running in the tray, where your hotkeys and the wheel keep working. Quit it from the tray icon.')+'</p></div><div class="acts">'+need(t('Open settings folder'),'g1')+need(t('Run the setup again'),'g2')+need(t('Show the tour again'),'g3')+need(t('Open the log'),'g4')+'</div>'+
   '<div class="card ab"><svg viewBox="0 0 112 112" aria-hidden="true"><g fill="none" stroke="#5f79ff"><circle cx="56" cy="56" r="50" stroke-width="7"/><circle cx="56" cy="56" r="32" stroke-width="7"/></g><circle cx="56" cy="56" r="12" fill="#5f79ff"/></svg><div><h4>Echo Ring</h4><p>'+t('Version {}','1.0.0')+'</p><p class="sub">'+t('A lightweight soundboard for Windows gamers. Free and open source (GPL 3.0 licence).')+'</p><p class="sm">'+t('MP3 encoding by LAME (LGPL). Audio decoding by Symphonia.')+'</p><p class="sm">'+t('Icons: 80 of our own, game-icons.net authors (CC BY 3.0), Fluent Emoji by Microsoft (MIT) and OpenMoji (CC BY-SA 4.0).')+'</p></div></div>'}
var FRENCH=document.documentElement.lang==='fr'||!!T.Add;

/* The blue panel */
function bars(x,n,H){var o=[];for(var i=0;i<n;i++){var a=Math.floor(i*x.length/n),b=Math.floor((i+1)*x.length/n),m=0;for(var j=a;j<b;j+=3)m=Math.max(m,Math.abs(x[j]));o.push(Math.max(.04,Math.min(1,m/.75))*H)}return o}
function wave(s){return '<svg class="wv" viewBox="0 0 399 70" preserveAspectRatio="none" aria-hidden="true" fill="#fff">'+bars(cooked(s),57,70).map(function(q,i){return '<rect x="'+(i*7+1.500)+'" y="'+(35-q/2).toFixed(1)+'" width="4.500" height="'+q.toFixed(1)+'" rx="1"/>'}).join('')+'</svg>'}
var FX=[['speed','Speed',50,200,'%'],['pitch','Pitch',-12,12,''],['bass','Bass',0,15,' dB'],['fried','Fried',0,100,'%'],['reverb','Reverb',0,100,'%']];
function val(f){var v=sel.fx[f[0]];return(f[0]==='bass'||(f[0]==='pitch'&&v>0)?'+':'')+v+(f[4]==='%'?' %':f[4])}
function info(s){return (cooked(s).length/R).toFixed(2)+' s'+(s.plays?'  ·  '+t('Played {n} times, last {ago}',{n:s.plays,ago:ago(s.last)}):'')}
function sdd(key,a){return '<button class="dd" data-a="sdrop" data-o="'+key+'" data-l="'+a.join('|')+'" data-k="'+key+'" aria-haspopup="true"><span>'+t(sel[key])+'</span></button>'}
function det(){
  var d=$('det'),s=sel;if(!d)return;if(!s){d.innerHTML='';return}
  d.innerHTML='<div class="top"><span class="tile">'+ic(s,'bigi')+'<button data-a="need" data-k="pen" aria-label="'+h(t('Change the icon'))+'">'+G.pen+'</button></span><div class="who"><h4>'+h(s.name)+'</h4><small id="d-len">'+info(s)+'</small></div>'+star(s,'df')+
   '<div class="tgs">'+s.tags.map(function(x){return '<button class="tag '+x+'" data-a="untag" data-v="'+h(x)+'" data-k="ut'+h(x)+'" aria-label="'+h(t('Remove this tag')+': '+t(x))+'">'+h(t(x))+'</button>'}).join('')+(adding?'<input data-k="newtag" class="nt" maxlength="20" aria-label="'+t('+ tag')+'">':'<button class="pt" data-a="tag" data-k="tag">'+t('+ tag')+'</button>')+'</div>'+
   '<div id="d-wave">'+wave(s)+'</div><div class="two2"><button class="b white" data-a="hearsel" data-k="prev">'+t('Preview')+'</button><button class="b tr" data-a="trim" data-k="trim">'+t('Trim & fade')+'</button></div></div>'+
   '<div class="tabs" role="tablist">'+['Playing','Effects','File'].map(function(x){return '<button role="tab" data-a="tab" data-v="'+x+'" data-k="tab'+x+'" aria-selected="'+(tab===x)+'" aria-controls="d-pan">'+t(x)+'</button>'}).join('')+'</div><div class="pan" id="d-pan" role="tabpanel">'+
   (tab==='Playing'?'<div><span>'+t('Hotkey')+'</span>'+hk('s'+s.id,s.key,s.name)+'</div><label class="vo"><span>'+t('Volume')+'</span><input type="range" data-r="vol" data-k="vol"'+pos(s.vol,0,200)+'><output>'+s.vol+' %</output></label><div><span>'+t('Who hears it')+'</span>'+sdd('who',['Everyone','Mic only','Only me'])+'</div><div><span>'+t('Pressed again')+'</span>'+sdd('mode',['Overlap','Restart','Toggle'])+'</div>'
   :tab==='Effects'?'<div class="fx">'+FX.map(function(f){return '<label>'+t(f[1])+'<span><input type="range" data-r="'+f[0]+'" data-k="fx'+f[0]+'"'+pos(s.fx[f[0]],f[2],f[3])+'></span><output>'+val(f)+'</output></label>'}).join('')+'</div><p class="sm">'+t('Fried is distortion, like in loud memes. More bass makes it break up more.')+'</p><div><label class="ck"><input type="checkbox" data-c="back" data-k="back"'+(s.fx.back?' checked':'')+'>'+t('Play backwards')+'</label>'+btn('reset',t('Reset'),'reset','',plain(s.fx)?' disabled':'')+'</div>'
   :'<p>'+h(s.file)+'</p><p class="sm">Echo Ring\\'+(s.replay?'Replays':'sounds')+'</p><div class="fl">'+need(t('Show in folder'),'sif')+btn('del1',t('Remove'),'del1','red')+'</div>')+'</div>'}

/* Trim & fade */
function trimBox(){
  var d=$('trim');[].forEach.call(root.children,function(e){if(e!==d)e.inert=!!trim});if(!trim){d.innerHTML='';return}
  var q=bars(raw(trim.s),390,150);
  d.innerHTML='<div class="mo" role="dialog" aria-modal="true" aria-label="'+h(t('Trim & fade: {}',trim.s.name))+'"><div class="mh"><h4>'+h(t('Trim & fade: {}',trim.s.name))+'</h4><span>'+t('Length:')+' <b id="d-tl"></b></span></div><p class="sm">'+t('Drag the edges to cut, the round handles to fade. Click the waveform to listen from there. Space plays or stops.')+'</p>'+
   '<div class="tw" id="d-tw"><svg viewBox="0 0 780 170" preserveAspectRatio="none" aria-hidden="true"><path fill="var(--link)" d="'+q.map(function(v,i){return 'M'+i*2+' '+(85-v/2).toFixed(1)+'h1.500v'+v.toFixed(1)+'h-1.500z'}).join('')+'"/></svg><i class="cutl"></i><i class="cutr"></i><i class="e a"></i><i class="e z"></i><i class="f a"></i><i class="f z"></i></div>'+
   '<div class="fl tn">'+[['a','Start'],['b','End'],['i','Fade in'],['o','Fade out']].map(function(x){return '<label>'+t(x[1])+' <span class="nu"><input type="number" step="0.05" min="0" max="'+trim.L.toFixed(2)+'" data-t="'+x[0]+'" data-k="t'+x[0]+'"> s</span></label>'}).join('')+'</div>'+
   '<div class="fl mf"><button class="b blue w" data-a="tplay" data-k="tplay">'+t('Play')+'</button>'+btn('treset',t('Reset'))+'<span class="r"></span>'+btn('tcancel',t('Cancel'))+btn('tsave',t('Save'),'tsave','blue w')+'</div></div>';trimShow()}
function trimShow(skip){
  var T1=trim,L=T1.L;T1.a=Math.max(0,Math.min(T1.a,L-.05));T1.b=Math.min(L,Math.max(T1.b,T1.a+.05));T1.i=Math.max(0,Math.min(T1.i,T1.b-T1.a));T1.o=Math.max(0,Math.min(T1.o,T1.b-T1.a-T1.i));
  var w=$('tw'),p=function(c,x){w.querySelector(c).style.left=x/L*100+'%'};p('.e.a',T1.a);p('.e.z',T1.b);p('.f.a',T1.a+T1.i);p('.f.z',T1.b-T1.o);w.querySelector('.cutl').style.width=T1.a/L*100+'%';w.querySelector('.cutr').style.width=(1-T1.b/L)*100+'%';
  $('tl').textContent=(T1.b-T1.a).toFixed(2)+' s';[].forEach.call(root.querySelectorAll('[data-t]'),function(e){if(e!==skip)e.value=T1[e.dataset.t].toFixed(2)})}
function trimmed(from){var c=Object.assign({},trim.s,{trim:{a:from||trim.a,b:trim.b,i:from?0:trim.i,o:trim.o},key2:'',pub:true});return c}

/* What the bottom bar and the message line say. */
function say(x){var e=$('say');if(e)e.textContent=x}
function bar(x){if(x)say(x);var l=live[live.length-1];$('now').innerHTML=l?'<b>'+h(l.s.name)+'</b><i><i id="d-prog"></i></i>':'<span>'+t('Nothing playing')+'</span>';if(l)tick()}
function tick(){var l=live[live.length-1],e=$('prog');if(!l||!e)return;e.style.width=Math.min(100,(ctx.currentTime-l.t)*R/l.x.length*100)+'%';requestAnimationFrame(tick)}
function mark(){[].forEach.call(root.querySelectorAll('#d-rows li,.pub li'),function(e){e.classList.toggle('go',live.some(function(l){return l.s.id==e.dataset.s}))})}
function bsw(key,label){return '<button class="bs" role="switch" aria-checked="'+S[key]+'" data-a="flip" data-o="'+key+'" data-k="b'+key+'"><i></i>'+t(label)+'</button>'}
function foot(){
  $('ctl').innerHTML='<span class="vs">'+[['others','Sounds: others'],['me','Sounds: me']].map(function(x){return '<label>'+t(x[1])+'<input type="range" data-o="'+x[0]+'" data-k="b'+x[0]+'"'+pos(S[x[0]],0,200)+'></label>'}).join('')+'</span>'+
   '<button class="hm" data-a="flip" data-o="hear" data-k="bhear" aria-pressed="'+S.hear+'">'+G.phones+t('Hear myself')+'</button>'+bsw('mic','Mic')+'<button class="hm vo" data-a="voice" data-k="bvoice" aria-haspopup="true" aria-pressed="'+(S.voice!==VOICES[0])+'">'+t(S.voice===VOICES[0]?'Live voice':S.voice)+'<u></u></button>'+bsw('nr','Noise reduction')+bsw('norm','Same loudness')}
function toast(x,undo){clearTimeout(toast.t);var e=$('toast');e.innerHTML='<span>'+h(x)+'</span>'+(undo?'<button class="b blue" data-a="undo" data-k="undo">'+t('Undo')+'</button>':'')+'<button class="x" data-a="untoast" data-k="untoast" aria-label="'+h(t('Close'))+'">✕</button>';e.hidden=false;toast.t=setTimeout(function(){e.hidden=true},undo?12000:5000)}

function acts(){var a=[{act:'last',name:t('Last replay'),g:G.last},{act:'r1',name:t('Save replay'),g:num(S.r1),key:K.r1}];if(S.r2on)a.push({act:'r2',name:t('Save long replay'),g:num(S.r2),key:K.r2});a.push({act:'stop',name:t('Stop all sounds'),g:G.stop,key:K.stop});return a}
function found(){
  var q=low(qs.trim()),l,e=root.querySelector('.qi input');if(!e)return;
  if(!q){var f=S.qfirst;l=sounds.filter(function(s){return f==='Favourites'?s.fav:f==='Most played'?s.plays:s.last});if(f!=='Favourites')l.sort(function(a,b){return f==='Most played'?b.plays-a.plays:b.last-a.last});if(S.qact)l=acts().concat(l)}
  else l=(S.qinc?acts():[]).concat(sounds).map(function(s){var n=low(s.name),w=n.split(/[\s-]+/),k=0,j=0;
     if(n.indexOf(q)===0)k=5;else if(w.some(function(x){return x.indexOf(q)===0}))k=4;else if(w.map(function(x){return x[0]}).join('').indexOf(q)===0)k=3;else if(n.indexOf(q)>0)k=2;else{for(var i=0;i<n.length&&j<q.length;i++)if(n[i]===q[j])j++;if(j===q.length)k=1}
     if(!k&&!s.act&&((S.qtags&&s.tags.some(function(x){return low(t(x)).indexOf(q)===0}))||(S.qfile&&s.file.indexOf(q)>=0)))k=1;
     return{k:k,s:s}}).filter(function(x){return x.k}).sort(function(a,b){return b.k-a.k||(b.s.plays||0)-(a.s.plays||0)}).map(function(x){return x.s});
  hits=l.slice(0,S.qn);qi=Math.max(0,Math.min(qi,hits.length-1));$('qc').textContent=hits.length;
  $('res').innerHTML=hits.map(function(s,i){return '<li role="option" id="d-o'+i+'" data-a="hit" data-v="'+i+'" aria-selected="'+(i===qi)+'">'+(s.act?'<i class="ic ac '+s.act+'">'+s.g+'</i>':ic(s))+'<span>'+h(s.name)+(s.act?'':'<small>'+s.tags.map(function(x){return h(t(x))}).join(', ')+(s.plays?' · ×'+s.plays:'')+'</small>')+'</span><kbd>'+(s.key||'')+'</kbd>'+(S.qnum?'<b>'+(i+1)+'</b>':'')+'</li>'}).join('')||'<li class="none">'+t('No match')+'</li>';
  if(hits.length)e.setAttribute('aria-activedescendant','d-o'+qi);else e.removeAttribute('aria-activedescendant')}
function act(a,flip){var me=(S.qwho==='Only me')!==!!flip;if(a==='stop')stopAll();else if(a==='last'){var r=sounds.filter(function(x){return x.replay});if(r.length)play(r[r.length-1],me)}else saveReplay(S[a])}
function hit(i,flip){var s=hits[i];if(!s)return;qi=i;if(s.act)act(s.act,flip);else play(s,(S.qwho==='Only me')!==!!flip);
  if(view==='search'){qs='';qi=0;root.querySelector('.qi input').value='';found()}}
function setMe(){if(out)out.gain.value=S.me/140}

function $(n){return document.getElementById('d-'+n)}
var SC=['#d-rows','#d-tags','#d-main','#d-wl','#d-det','#d-pub'];
function keep(f){var a=document.activeElement,k=root.contains(a)&&a.dataset.k,at=a&&a.selectionStart,sc=SC.map(function(q){var e=root.querySelector(q);return e?e.scrollTop:0});f();
  SC.forEach(function(q,i){var e=root.querySelector(q);if(e&&sc[i])e.scrollTop=sc[i]});
  if(k){var e=root.querySelector('[data-k="'+k.replace(/["\\]/g,'\\$&')+'"]');if(e&&e!==document.activeElement){e.focus({preventScroll:true});if(e.type==='text')e.setSelectionRange(at,at)}}}
function all(){keep(function(){side();main();foot()})}
function draw(){keep(function(){main();foot()})}
function theme(){var l=S.look==='Light'||(S.look==='Same as Windows'&&matchMedia('(prefers-color-scheme:light)').matches);root.classList.toggle('lt',l)}

/* Menus that open under or over a button. */
function menu(b,items,pick,extra){
  var e=$('menu'),r=root.getBoundingClientRect(),z=r.width/root.offsetWidth,q=b.getBoundingClientRect();
  if(!e.hidden&&menu.b===b.dataset.k){shut();return}
  menu.b=b.dataset.k;menu.pick=pick;e.innerHTML=items.map(function(x,i){return x.html?'<button class="rich" data-m="'+x.v+'">'+x.html+'</button>':'<button data-m="'+h(x.v)+'" aria-pressed="'+!!x.on+'">'+h(x.n)+'</button>'}).join('')+(extra||'');e.hidden=false;
  e.style.minWidth=q.width/z+'px';var W=e.offsetWidth,H=e.offsetHeight,x=(q.left-r.left)/z,y=(q.bottom-r.top)/z+1;if(y+H>root.offsetHeight-4)y=Math.max(4,(q.top-r.top)/z-H-4);
  e.style.left=Math.max(4,Math.min(x,root.offsetWidth-W-6))+'px';e.style.top=y+'px';var f=e.querySelector('[aria-pressed=true]')||e.querySelector('button');if(f)f.focus({preventScroll:true})}
function shut(){var e=$('menu');if(e.hidden)return;e.hidden=true;var b=root.querySelector('[data-k="'+menu.b+'"]');if(b)b.focus({preventScroll:true})}
function choice(b,l,now,set){menu(b,l.map(function(v){return{v:v,n:t(v),on:v===now}}),set)}

root.innerHTML='<div id="d-side" role="navigation" aria-label="'+h(t('Demo pages'))+'"></div><div id="d-main"></div><div id="d-bar"><button class="b white" data-a="stop" data-k="stop">'+t('Stop')+'</button><span id="d-now"></span><div id="d-ctl"></div></div><div id="d-trim"></div><div id="d-toast" role="status" hidden></div><div id="d-menu" hidden></div>';
all();bar();
/* The window keeps the app's real size and is only made a little smaller when the page is narrower. */
function fit(){var w=root.parentNode.clientWidth;root.style.zoom=w>=1060?Math.min(1,w/1280):1;root.classList.toggle('wide',w>=1060)}
fit();addEventListener('resize',fit);

/* ---------- Clicks and keys ---------- */
function by(e){var x=e.closest('[data-s]'),i=x&&+x.dataset.s;return sounds.concat(pub).filter(function(s){return s.id===i})[0]}
function both(){keep(function(){side();rows();det()})}
function setKey(k,v){if(v){for(var q in K)if(K[q]===v)K[q]='';sounds.forEach(function(s){if(s.key===v)s.key=''});pages.forEach(function(p){if(p.key===v)p.key=''})}
  if(/^s\d/.test(k))sounds.forEach(function(s){if('s'+s.id===k)s.key=v});else if(/^pg\d/.test(k))pages[+k.slice(2)].key=v;else K[k]=v}
function drop(s){var i=sounds.indexOf(s);if(i<0)return;removed={s:s,i:i,slots:[]};pages.forEach(function(p){p.slots.forEach(function(x,j){if(x===s){removed.slots.push([p,j]);p.slots[j]=null}})});sounds.splice(i,1);if(sel===s)sel=list()[0]||sounds[0];all();toast(t('{} removed',s.name),true)}
var DO={
 need:function(){toast(t('This part needs the app.'))},main:draw,
 go:function(e){var v=e.dataset.v;query='';sharing=false;ticks=[];grab='';adding=false;view=v;if(isList()&&list().length&&list().indexOf(sel)<0)sel=list()[0];all();$('main').scrollTop=0;if(v==='search'&&matchMedia('(hover:hover)').matches)root.querySelector('.qi input').focus({preventScroll:true})},
 play:function(e){sel=by(e);play(sel);both()},hear:function(e){play(by(e),true)},hearsel:function(){play(sel,true)},
 pick:function(e){sel=by(e);adding=false;keep(function(){rows();det()})},fav:function(e){var s=by(e);s.fav=!s.fav;both()},
 tick:function(e){var s=by(e),i=ticks.indexOf(s);if(i<0)ticks.push(s);else ticks.splice(i,1);keep(rows)},every:function(e){var on=e.getAttribute('aria-checked')==='true';ticks=on?[]:list().slice();keep(rows)},
 share:function(){sharing=!sharing;if(!sharing)ticks=[];if($('rows'))keep(rows);else{view='all';all()}},unshare:function(){sharing=false;ticks=[];keep(rows)},
 add0:function(e){menu(e,[['f',G.pc,'Audio files','MP3, WAV, OGG and more, or drop them on this window',''],['r',G.pc,'Echo Ring file','A friend sent you an .echoring file',''],['l',G.lock,'Private link','A friend sent you a link','lk'],['p',G.globe,'Public sounds','Published by people who use Echo Ring','gl']].map(function(x){return{v:x[0],html:'<i class="'+x[4]+'">'+x[1]+'</i><span><b>'+t(x[2])+'</b><small>'+t(x[3])+'</small></span>'}}),function(v){if(v==='p'){view='browse';S.ptab='Sounds';all()}else DO.need()})},
 sort:function(e){choice(e,['Last added','First added','Name','Tag','Most played','Recently played','Length'],S.sort,function(v){S.sort=v;draw()});var m=$('menu');if(!m.hidden)m.insertAdjacentHTML('beforeend','<hr>'+ck('top','Favourites on top'))},
 drop:function(e){var o=e.dataset.o;choice(e,e.dataset.l.split('|'),S[o],function(v){S[o]=v;draw()})},sdrop:function(e){var o=e.dataset.o;choice(e,e.dataset.l.split('|'),sel[o],function(v){sel[o]=v;keep(det)})},
 voice:function(e){choice(e,VOICES,S.voice,function(v){S.voice=v;keep(foot)})},mouse:function(e){var k=e.dataset.v;menu(e,['Mouse1','Mouse2','Mouse3'].map(function(v){return{v:v,n:v}}),function(v){setKey(k,v);draw()})},
 lang:function(e){menu(e,[{v:'en',n:'English',on:!FRENCH},{v:'fr',n:'Français',on:FRENCH}],function(v){var a=document.querySelector('.lang a[lang='+v+']');if(a&&(v==='fr')!==FRENCH)a.click()})},
 set:function(e){S[e.dataset.o]=e.dataset.v;openSet=-1;if(e.dataset.o==='look')theme();draw();if(e.dataset.o==='set')$('main').scrollTop=0},flip:function(e){var o=e.dataset.o;S[o]=!S[o];if(isList())keep(foot);else draw()},
 save:function(e){saveReplay(S[e.dataset.v])},rset:function(){view='settings';S.set='Replays';all()},tokeys:function(){view='keys';all()},stop:stopAll,tab:function(e){tab=e.dataset.v;keep(det)},reset:function(){sel.fx=fx0();keep(det)},
 del:function(e){drop(by(e))},del1:function(){drop(sel)},undo:function(){if(removed){sounds.splice(removed.i,0,removed.s);removed.slots.forEach(function(x){if(!x[0].slots[x[1]])x[0].slots[x[1]]=removed.s});sel=removed.s;removed=null;all()}$('toast').hidden=true},untoast:function(){$('toast').hidden=true},
 tag:function(){adding=true;det();root.querySelector('.nt').focus()},untag:function(e){sel.tags=sel.tags.filter(function(x){return x!==e.dataset.v});both()},
 grab:function(e){grab=e.dataset.v;keep(isList()?det:main)},unkey:function(e){setKey(e.dataset.v,'');isList()?both():draw()},
 vote:function(e){var c=e.closest('[data-c]'),s=c?sets[c.dataset.c]:by(e);s.my=!s.my;s.up+=s.my?1:-1;keep(found2)},openset:function(e){var i=+e.closest('[data-c]').dataset.c;openSet=openSet===i?-1:i;keep(found2)},
 add:function(e){var s=by(e);if(s.got)return;s.got=true;var c=sound('x',s.icon,[]);c.name=s.name;c.file=s.file;c.make=s.make;sounds.push(c);all();bar(t('{} is now in All sounds.',s.name))},
 fold:function(e){if(e.dataset.v==='keys')keysOpen=!keysOpen;else lookOpen=!lookOpen;draw()},chip:function(e){S.wshow=e.dataset.v;keep(wlist)},
 page:function(e){page=+e.dataset.v;draw()},slot:function(e){play(pages[page].slots[+e.dataset.v])},
 newpage:function(){pages.push({name:t('Page {}',pages.length+1),slots:[null,null,null,null,null,null,null,null]});page=pages.length-1;editing=true;draw();root.querySelector('[data-k=pname]').select()},editpage:function(){editing=!editing;draw()},
 move:function(e){var j=page+ +e.dataset.v,p=pages.splice(page,1)[0];pages.splice(j,0,p);page=j;draw()},delpage:function(){pages.splice(page,1);page=Math.max(0,page-1);draw()},
 put:function(e){var s=by(e),P=pages[page],i=P.slots.indexOf(null);if(i<0)return;P.slots[i]=s;draw();bar(t('{a} added to {b}',{a:s.name,b:P.name}))},
 off:function(e){var s=by(e),P=pages[page];P.slots[P.slots.indexOf(s)]=null;draw();bar(t('{a} removed from {b}',{a:s.name,b:P.name}))},
 hit:function(e,ev){hit(+e.dataset.v,ev.shiftKey)},
 trim:function(){var L=raw(sel).length/R,x=sel.trim||{a:0,b:L,i:0,o:0};trim={s:sel,L:L,a:x.a,b:x.b,i:x.i,o:x.o};trimBox();root.querySelector('[data-k=tplay]').focus({preventScroll:true})},
 tplay:function(){if(live.some(function(l){return l.s.id===trim.s.id}))stopAll();else play(trimmed(),true)},treset:function(){trim.a=trim.i=trim.o=0;trim.b=trim.L;trimShow()},
 tcancel:function(){stopAll();trim=null;trimBox();var b=root.querySelector('[data-k=trim]');if(b)b.focus({preventScroll:true})},
 tsave:function(){var x=trim;x.s.trim=x.a||x.i||x.o||x.L-x.b>.001?{a:x.a,b:x.b,i:x.i,o:x.o}:null;DO.tcancel();keep(det)}};
root.addEventListener('click',function(ev){
  var m=ev.target.closest('[data-m]');if(m){var f=menu.pick;shut();f(m.dataset.m);return}
  if(ev.target.closest('#d-menu'))return;
  var e=ev.target.closest('[data-a]');if(!$('menu').hidden&&!(e&&e.dataset.k===menu.b))$('menu').hidden=true;
  if(grab&&!(e&&e.dataset.a==='grab')){grab='';if(!e){draw();return}}
  if(e&&!e.disabled)DO[e.dataset.a](e,ev)});
document.addEventListener('click',function(ev){if(!root.contains(ev.target)&&ev.isTrusted)$('menu').hidden=true});
function slide(e){e.style.setProperty('--p',(e.value-e.min)/(e.max-e.min))}
root.addEventListener('input',function(ev){var e=ev.target,k=e.dataset.k,r=e.dataset.r,o=e.dataset.o;
  if(e.type==='range')slide(e);
  if(k==='q'){query=e.value;rows()}else if(k==='pq'){pq=e.value;found2()}else if(k==='wq'){wq=e.value;wlist()}else if(k==='qs'){qs=e.value;qi=0;found()}
  else if(k==='pname'){pages[page].name=e.value;root.querySelector('.pn').textContent=e.value;root.querySelector('[data-k=pg'+page+']').firstChild.data=e.value+' '}
  else if(e.dataset.t){var v=parseFloat(e.value);if(!isNaN(v)){trim[e.dataset.t]=v;trimShow(e)}}
  else if(o&&e.type==='range'){S[o]=+e.value;if(o==='me')setMe();var out1=e.nextElementSibling;if(out1)out1.textContent=shown(o,e.value,e.dataset.u);
    [].forEach.call(root.querySelectorAll('input[type=range][data-o='+o+']'),function(x){if(x!==e){x.value=e.value;slide(x);if(x.nextElementSibling)x.nextElementSibling.textContent=shown(o,e.value,x.dataset.u)}});
    if(/^(label|wicon|mid|space)$/.test(o)){var w=document.createElement('div');w.innerHTML=wheel();$('wheel').replaceWith(w.querySelector('#d-wheel'))}else if(o==='qn')found();else if(o==='qop')root.querySelector('.qs').style.setProperty('--qo',e.value+'%')}
  else if(r){if(r==='vol')sel.vol=+e.value;else sel.fx[r]=+e.value;e.closest('label').querySelector('output').textContent=r==='vol'?sel.vol+' %':val(FX.filter(function(f){return f[0]===r})[0])}});
function rewave(){$('wave').innerHTML=wave(sel);$('len').textContent=info(sel);var b=root.querySelector('[data-k=reset]');if(b)b.disabled=plain(sel.fx)}
root.addEventListener('change',function(ev){var e=ev.target,r=e.dataset.r;
  if(e.dataset.c==='back'){sel.fx.back=e.checked;rewave()}else if(e.type==='checkbox'&&e.dataset.o){S[e.dataset.o]=e.checked;draw()}else if(r&&r!=='vol')rewave()});
function combo(ev){var c=ev.code,n=/^Digit/.test(c)?c.slice(5):/^Key/.test(c)?c.slice(3):/^(Control|Alt|Shift|Meta|OS)/.test(c)?'':c==='Space'?'Space':/^Numpad\d/.test(c)?'Num'+c.slice(6):ev.key;return n&&(ev.ctrlKey?'Ctrl+':'')+(ev.altKey?'Alt+':'')+(ev.shiftKey?'Shift+':'')+n}
root.addEventListener('keydown',function(ev){
  var k=ev.target.dataset.k,c=combo(ev);
  if(grab){if(ev.key==='Tab')return;ev.preventDefault();if(!c)return;if(ev.key!=='Escape')setKey(grab,c);grab='';isList()?both():draw();return}
  if(!$('menu').hidden){var l=[].slice.call($('menu').querySelectorAll('button,input')),i=l.indexOf(document.activeElement);if(ev.key==='Escape'){ev.preventDefault();shut()}else if(ev.key==='ArrowDown'||ev.key==='ArrowUp'){ev.preventDefault();l[(i+(ev.key==='ArrowDown'?1:-1)+l.length)%l.length].focus()}return}
  if(trim){if(ev.key==='Escape')DO.tcancel();else if(ev.key===' '&&ev.target.tagName!=='BUTTON'){ev.preventDefault();DO.tplay()}return}
  if(k==='newtag'){if(ev.key==='Enter'){var x=ev.target.value.trim().toLowerCase(),own=Object.keys(tagsUsed()).filter(function(q){return t(q)===x})[0]||x;if(own&&sel.tags.indexOf(own)<0)sel.tags.push(own);adding=false;both();root.querySelector('[data-k=tag]').focus()}else if(ev.key==='Escape'){adding=false;det()}return}
  if(c&&(ev.ctrlKey||ev.altKey||/^F\d/.test(c))){
    var s=sounds.filter(function(s){return s.key===c})[0],p=pages.filter(function(p){return p.key===c})[0],a=Object.keys(K).filter(function(q){return K[q]===c})[0];
    if(s)play(s);else if(p){view='wheel';page=pages.indexOf(p);all()}else if(a==='stop'||a==='r1'||a==='r2')act(a);else if(a==='mic'){S.mic=!S.mic;keep(foot)}else if(a==='qs'){view='search';all();root.querySelector('.qi input').focus({preventScroll:true})}else if(a&&a[0]==='v'){S.voice=S.voice===a.slice(1)?VOICES[0]:a.slice(1);keep(foot)}else return;
    ev.preventDefault();return}
  if(ev.target.getAttribute('role')==='tab'&&/^Arrow(Left|Right)$/.test(ev.key)){var ts=['Playing','Effects','File'];tab=ts[(ts.indexOf(tab)+(ev.key==='ArrowRight'?1:2))%3];det();root.querySelector('[data-k="tab'+tab+'"]').focus();return}
  if(k!=='qs')return;
  if(ev.key==='ArrowDown'||ev.key==='ArrowUp'){ev.preventDefault();qi=(qi+(ev.key==='ArrowDown'?1:-1)+hits.length)%Math.max(1,hits.length);found()}
  else if(ev.key==='Enter'){ev.preventDefault();hit(qi,ev.shiftKey)}
  else if(ev.key==='Escape'){qs='';qi=0;ev.target.value='';found()}
  else if(S.qnum&&/^[1-9]$/.test(ev.key)){ev.preventDefault();hit(ev.key-1,false)}});
/* The wheel: point, drag or tap. The buttons on it are for the keyboard. */
function where(ev){var w=(ev.target.closest&&ev.target.closest('.wheel'))||(aim!==-1&&$('wheel'));if(!w)return -1;var b=w.getBoundingClientRect(),n=pages[page].slots.length,x=(ev.clientX-b.left)/b.width*380-190,y=(ev.clientY-b.top)/b.height*380-190,r=Math.hypot(x,y);return r<rr()||r>200?-1:((Math.round(Math.atan2(x,-y)/(2*PI/n))%n)+n)%n}
function light(i){aim=i;[].forEach.call(root.querySelectorAll('.wheel path'),function(p){p.classList.toggle('aim',+p.dataset.i===i)})}
root.addEventListener('pointermove',function(ev){if(drag)return pull(ev);if($('wheel')&&(aim!==-1||ev.target.closest('.wheel')))light(where(ev))});
root.addEventListener('pointerup',function(ev){if(drag){drag='';return}if(!ev.target.closest('.wheel'))return;var s=pages[page].slots[where(ev)];if(s)play(s)});
root.addEventListener('pointerleave',function(){if(aim!==-1)light(-1)});
/* Trim & fade: the nearest handle follows the pointer; a click anywhere else listens from there. */
var drag='';
function atT(ev){var b=$('tw').getBoundingClientRect();return Math.max(0,Math.min(1,(ev.clientX-b.left)/b.width))*trim.L}
function pull(ev){var x=atT(ev);if(drag==='a')trim.a=Math.min(x,trim.b-.05);else if(drag==='b')trim.b=Math.max(x,trim.a+.05);else if(drag==='i')trim.i=x-trim.a;else trim.o=trim.b-x;trimShow()}
root.addEventListener('pointerdown',function(ev){
  if(!trim||!ev.target.closest('.tw'))return;ev.preventDefault();var b=$('tw').getBoundingClientRect(),x=atT(ev),near=function(v){return Math.abs(x-v)/trim.L*b.width<14},topp=(ev.clientY-b.top)/b.height<.16;
  drag=topp&&near(trim.a+trim.i)?'i':topp&&near(trim.b-trim.o)?'o':near(trim.a)?'a':near(trim.b)?'b':'';
  if(drag){try{ev.target.setPointerCapture(ev.pointerId)}catch(e){}}else if(x>trim.a&&x<trim.b){stopAll();play(trimmed(x),true)}});
})();
