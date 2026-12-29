// Stage 1: node pack2.js render <part> <parts> ; Stage 2: node pack2.js join
const fs=require('fs'),path=require('path'),sharp=require('sharp'),{Resvg}=require('@resvg/resvg-js');
const G='/tmp/w/repos/gicons/',O='/tmp/w/out/',OUT='/tmp/w/release/';fs.mkdirSync(O+'p',{recursive:true});fs.mkdirSync(OUT,{recursive:true});
const cur=JSON.parse(fs.readFileSync('/tmp/w/cur/list.json'));
const om=JSON.parse(fs.readFileSync('/tmp/w/openmoji/package/chars.json'));
// Characters, vehicles and objects from films, comics and games, and hate or political symbols: never offered.
const NO=/^(pac-?man|bullet-bill|harry-potter|triforce|companion-cube|death-star|light-sabers|lightning-saber|bat-leth|wolverine|jason-mask|spider-mask|minions$|evil-minion|bully-minion|american-shield|pokecog|dragon-balls|sonic-shoes|hobbit-|captain-america|bat-mask|power-ring|tardis|dalek|space-invader|invader|diablo-skull|mecha-mask|android-mask|king-ju|mario|staryu|super-mushroom|metroid|james-bond|death-note|playstation|freemason|rapidshare|tetris|barbed-coil$|spock|vulcan|ufo-abduct)|sickle|swastika|nazi|confederate|-brick$/;
const KEEP=/^(clay-brick|brick)/;
// colour, picker category, words
const R=[
['pink','Health & food',/heart|heal|medic|pill|syringe|bandage|hospital|doctor|stethoscope|drip|caduceus|love|kiss|food|cake|cookie|candy|meat|steak|bread|pizza|burger|beer|wine|soup|cheese|apple|fruit|berry|banana|cherry|pie|chicken|egg|egg|donut|ice-cream|sausage|bacon|drink|cup|coffee|tea|bowl|cooking|knife-fork|lollipop|carrot|potato|corn|pepper|onion|grape|lemon|orange|peach|pear|pumpkin|tomato|noodle|sushi|sandwich|taco/],
['gold','Loot & rewards',/chest$|treasure|coin|gold|gem|diamond|crystal|jewel|crown|trophy|medal|money|cash|loot|key|ring|necklace|pearl|emerald|ruby|ingot|award|laurel|star|prize|crate|purse|wallet|bank|podium|ribbon|scroll|map|card|dice|chess/],
['orange','Explosions & fire',/explo|bomb|grenade|dynamite|fire|flame|burn|lava|volcano|nuclear|missile|rocket|torch|blast|detonator|inferno|meteor|mine$|minefield|sparky|match/],
['steel','Weapons & armour',/sword|axe|gun|rifle|pistol|revolver|bow|arrow|dagger|knife|blade|spear|mace|hammer|flail|shotgun|ammo|bullet|shield|armor|armour|helm|gauntlet|breastplate|weapon|halberd|katana|shuriken|cannon|saber|sabre|scythe|trident|whip|ak47|uzi|mp5|crosshair|winchester|sling|club$|baton|boomerang|staff|visor|mail|target|glove|boot|pauldron|greave|tank/],
['red','Danger & combat',/skull|death|dead|blood|bone|grave|tomb|coffin|punch|fist|kick|headshot|poison|toxic|radio(active)|hazard|trap|slash|claw|bite|wound|broken|crack|shatter|siren|alarm|biohazard|noose|guillotine|decapitat|prison|handcuff|angry|rage|battered|strike|fight|boxing|pain|sharp|spike|execut|sacrific/],
['purple','Magic & monsters',/magic|spell|wizard|witch|rune|portal|ghost|demon|devil|dragon|vampire|zombie|monster|tentacle|eye|orb|curse|mage|sorcer|goblin|troll|orc|ogre|minotaur|hydra|golem|imp|spectre|spirit|mummy|werewolf|cyclops|gargoyle|occult|potion|cauldron|wand|spider|evil|daemon|kraken|gorgon|medusa|alien|unicorn|centaur|mermaid|totem|holy|angel|moon|star|cultist|beast|cerberus|chimera|griffin|harpy|fairy/],
['cyan','Tech & weather',/robot|mech|circuit|computer|laser|radar|satellite|space|astronaut|energy|battery|electric|lightning|thunder|plug|processor|drone|camera|phone|radio|tv|screen|console|controller|gamepad|joystick|microphone|speaker|sound|music|guitar|drum|piano|note|ice|snow|frozen|frost|rain|cloud|wind|water|wave|ocean|tornado|storm|bolt|gear|cog|cyborg|teleport|ufo|submarine|car|plane|jet|helicopter|ship|boat|truck|bike|train|bus|wheel|engine|sail|anchor/],
['green','Animals & nature',/cat|dog|wolf|bear|bird|eagle|owl|raven|crow|snake|rat|mouse|fish|shark|whale|horse|cow|pig|sheep|goat|rabbit|deer|boar|lion|tiger|elephant|monkey|gorilla|frog|turtle|lizard|raptor|dinosaur|rex|bee|ant|butterfly|beetle|bug|insect|worm|snail|crab|squid|octopus|duck|swan|penguin|bat|fox|hedgehog|paw|feather|tree|leaf|leaves|flower|plant|root|mushroom|forest|grass|cactus|vine|seed|rose|lotus|acorn|clover|mountain|island|desert|sun|earth|world|run|sprint|walk|jump|climb|ball$/],
['orange','People & places',/face|head|person|man$|woman|king|queen|knight|samurai|ninja|viking|pirate|cowboy|soldier|guard|monk|priest|farmer|miner|clown|police|hand|finger|thumb|arm|leg|foot|brain|muscle|hair|beard|mustache|hat|cap$|mask|castle|house|tower|temple|church|village|city|door|gate|bridge|tent|camp|shop|statue|pyramid|throne|stage|flag|party|sport|dance|sit|baby|family|conversation|talk|shout|laugh|smile/]];
const X={'Tools & symbols':0};
const WS=R.map(([c,k,r])=>[c,k,r.source.replace(/\$/g,'').replace(/radio\(active\)/,'radioactive').split('|')]);
const kind=n=>{const t=n.split('-');for(const [c,k,w] of WS)for(const x of w){if(x.includes('-')?n.includes(x):t.some(y=>y===x||y===x+'s'||y===x+'es'||(x.length>=5&&y.startsWith(x))))return[c,k]}return['blue','More game icons']};
const giList=()=>{const L=[];const seen=new Set();const have=new Set(cur.filter(e=>e.id.startsWith('gi:')).map(e=>e.id.slice(3)));
 (function walk(d){for(const f of fs.readdirSync(G+d).sort()){if(f==='.git'||f==='badges')continue;const p=d+f;if(fs.statSync(G+p).isDirectory())walk(p+'/');else if(f.endsWith('.svg')){const id=p.slice(0,-4),n=path.basename(id);
  const no=NO.test(n)&&!KEEP.test(n);if(no&&!have.has(id))continue;if(/^abstract-|^card-/.test(n)&&!have.has(id))continue;
  L.push({id,n,no})}}})('');return L};
const SUB={'delapouite/american-shield':'lorc/bordered-shield','delapouite/bullet-bill':'delapouite/heavy-bullets','delapouite/death-star':'lorc/ringed-planet','lorc/death-note':'delapouite/spell-book'};
module.exports={SUB,giList,kind,NO,cur};
const svg=id=>fs.readFileSync(G+id+'.svg','utf8').replace(/<path d="M0 0h512v512H0z"[^>]*\/>/,'').replace(/<svg /,'<svg style="background:#000" ').replace(/(<svg[^>]*>)/,'$1<rect width="512" height="512" fill="#000"/>');
const r=(s,w)=>new Resvg(s,{fitTo:{mode:'width',value:w}}).render().asPng();
if(require.main===module&&process.argv[2]==='list'){const L=giList();const c={};L.forEach(x=>{const k=kind(x.n)[1];(c[k]=c[k]||[]).push(x.n)});for(const k in c)console.log(k,c[k].length,c[k].filter((_,i)=>i%Math.ceil(c[k].length/14)==0).join(' '));console.log(L.length,'existing but not offered:',L.filter(x=>x.no).map(x=>x.id).join(' '));
 const miss=cur.filter(e=>e.id.startsWith('gi:')&&!L.find(x=>x.id===e.id.slice(3)));console.log('current ids missing upstream',miss.map(e=>e.id))}
if(require.main===module&&process.argv[2]==='render')(async()=>{const P=+process.argv[3],N=+process.argv[4];let bad=0;
 for(const [i,x] of giList().entries()){if(i%N!=P)continue;const f=O+'p/gi_'+x.id.replace(/\//g,'_')+'.png';if(fs.existsSync(f)&&!SUB[x.id])continue;try{await sharp(r(svg(SUB[x.id]||x.id),56)).greyscale().png({palette:true,colours:16,compressionLevel:9}).toFile(f)}catch(e){bad++;console.log(x.id,String(e).slice(0,80))}}
 console.log('part',P,'bad',bad)})();
if(require.main===module&&process.argv[2]==='fluent')(async()=>{const P=+process.argv[3],N=+process.argv[4];const fl=JSON.parse(fs.readFileSync('/tmp/w/fluent-emoji/package/icons.json'));
 const L=cur.filter(e=>e.id.startsWith('om:'));for(const [i,e] of L.entries()){if(i%N!=P)continue;const n=om[e.id.slice(3).toLowerCase()];const ic=n&&fl.icons[n];if(!ic)continue;
 await sharp(r(`<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 ${ic.width||fl.width||32} ${ic.height||fl.height||32}">${ic.body}</svg>`,64)).png({palette:true,colours:128,compressionLevel:9}).toFile(O+'p/'+e.f.replace('om_','fl_'))}
 console.log('fluent',P,'done')})();

if(require.main===module&&process.argv[2]==='join'){
 const ch=[...require('./concepts').C.map((c,i)=>[c[0],c[1].toLowerCase().replace(/,/g,''),c[2]]),...require('./concepts2'),...require('./concepts3')];const SOC=/ (discord|youtube|twitch|pop culture) ?/;
 const E=[];const slug=s=>s.toLowerCase().replace(/ /g,'-');
 const lic={};let flu=0,old=0;
 (async()=>{for(const [n,g,s] of ch)E.push(['er:'+slug(n),SOC.test(' '+g+' ')?'Streaming & pop culture':'Popular games',(n.toLowerCase()+' '+g+' game').replace(/ +/g,' '),255,await sharp(r(s,64)).png({palette:true,colours:128,compressionLevel:9}).toBuffer()]);
 const CO=['gold','red','cyan','green','purple','orange','steel','pink','blue'];
 for(const x of giList()){const [c,k]=kind(x.n);const src=SUB[x.id]||x.id;const a=src.split('/').slice(0,-1).join('/');lic[a]=(lic[a]||0)+1;
  E.push(['gi:'+x.id,x.no?'':k,x.n.replace(/-/g,' ')+' game',CO.indexOf(c),fs.readFileSync(O+'p/gi_'+x.id.replace(/\//g,'_')+'.png')])}
 for(const e of cur.filter(e=>e.id.startsWith('om:'))){const f=O+'p/'+e.f.replace('om_','fl_');const has=fs.existsSync(f);has?flu++:old++;E.push([e.id,e.cat,e.words,255,fs.readFileSync(has?f:'/tmp/w/cur/'+e.f)])}
 const bs=[Buffer.from('ERIP')];const u=(v,n)=>{const b=Buffer.alloc(n);n==1?b.writeUInt8(v):n==2?b.writeUInt16LE(v):b.writeUInt32LE(v);bs.push(b)};u(2,4);u(E.length,4);
 for(const [id,cat,w,c,p] of E){for(const s of [id,cat,w]){const b=Buffer.from(s);u(b.length,2);bs.push(b)}u(c,1);u(p.length,4);bs.push(p)}
 const B=Buffer.concat(bs);fs.writeFileSync(OUT+'icons.pack',B);
 const cc={};E.forEach(e=>cc[e[1]]=(cc[e[1]]||0)+1);console.log('bytes',B.length,'icons',E.length,cc,'fluent',flu,'openmoji kept',old);
 const ids=new Set(E.map(e=>e[0]));console.log('dup ids',E.length-ids.size,'old ids missing',cur.filter(e=>!ids.has(e.id)).length);
 fs.writeFileSync(O+'credits.json',JSON.stringify({lic,flu,old}))})()}
