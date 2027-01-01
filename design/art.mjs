import {execFileSync} from 'node:child_process'
import {writeFileSync} from 'node:fs'
function png(name,s,sz){
  execFileSync('rsvg-convert',['-w',String(sz),'-o','assets/'+name+'.png'],{input:s})
}
const palettes=[
['#101c39','#185078','#68e0db','#fcffe4','#91fae6','#26768a','#195475','#12384e','#0c2437','#081925'],
['#211d4e','#744395','#fda3a2','#fff2cd','#ffd2ba','#ab709b','#77477d','#4a3169','#2d2354','#151734'],
['#172548','#3269ac','#a2d9f4','#f3fbff','#b0efff','#518abd','#395c97','#274072','#1c2850','#131d3a'],
['#302043','#a95560','#ffb673','#fff7cd','#ffe6a4','#c76854','#a54851','#6d3656','#432949','#201c31'],
['#191942','#423e8d','#ac95fc','#ffebfa','#d5bdfd','#7966be','#554caa','#3b347c','#252358','#17163d']
]
for(let i=0;i<5;i++){
let seed=1187+i*257;function R(){seed=(1664525*seed+1013904223)>>>0;return seed/4294967296}
let [sky,horizon,glow,sun,halo,far,mid,near,cliff,deep]=palettes[i],cx=[753,705,750,760,680][i],cy=[111,125,112,125,125][i],r=[70,59,49,66,69][i];
let s='<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="300" viewBox="0 0 1000 300"><defs>'
function gradient(n,a,rad=false){const g=rad?'radialGradient':'linearGradient';s+='<'+g+' id="'+n+'" '+(rad?'':'x2="0%" y2="100%"')+'>'+a.map(([p,c,o=1])=>'<stop offset="'+p+'%" stop-color="'+c+'" stop-opacity="'+o+'"/>').join('')+'</'+g+'>'}
gradient('sky',[[0,sky],[47,horizon],[73,glow],[100,mid]])
gradient('light',[[0,halo,0.85],[42,glow,0.38],[100,glow,0]],true)
gradient('moon',[[0,sun],[80,halo],[100,glow]])
gradient('water',[[0,glow],[88,mid],[100,near]])
gradient('mtn',[[0,far],[100,horizon]])
s+='<linearGradient id="fade"><stop stop-color="#101929"/><stop offset=".25" stop-color="#121b2b" stop-opacity=".91"/><stop offset=".50" stop-color="#121b2b" stop-opacity=".42"/><stop offset=".75" stop-color="#121b2b" stop-opacity="0"/></linearGradient></defs>'
function path(d,c,o=1){s+='<path d="'+d+'" fill="'+c+'" opacity="'+o+'"/>'}
function circle(x,y,r,c,o=1){s+='<circle cx="'+x+'" cy="'+y+'" r="'+r+'" fill="'+c+'" opacity="'+o+'"/>'}
function ellipse(x,y,rx,ry,c,o=1){s+='<ellipse cx="'+x+'" cy="'+y+'" rx="'+rx+'" ry="'+ry+'" fill="'+c+'" opacity="'+o+'"/>'}
function rect(x,y,w,h,c,o=1){s+='<rect x="'+x+'" y="'+y+'" width="'+w+'" height="'+h+'" fill="'+c+'" opacity="'+o+'"/>'}
rect(0,0,1000,300,'url(#sky)');ellipse(cx,155,420,235,'url(#light)');
for(let j=0;j<270;j++){
 let x=R()*1000,y=R()*180,sz=.22+R()*.78;
 circle(x,y,sz,sun,.25+R()*.75);
 if(j%21==0)path('M'+x+' '+(y-4)+'l.75 3.25 3.25 .75 -3.25 .75 -.75 3.25 -.75 -3.25 -3.25 -.75 3.25 -.75Z',sun,.9)
}
for(let k=0;k<5;k++){let x=385+R()*605,y=18+R()*78;path('M'+x+' '+y+'l68 -24 -65 24.6Z',halo,.28);circle(x+2,y,.8,sun,.82)}
circle(cx,cy,r+18,'url(#light)');circle(cx,cy,r,'url(#moon)');
if(i===0||i===4){
s+='<g transform="translate('+cx+' '+cy+') rotate(-20)">';
for(const [a,b,width,alpha] of [[145,14,1,.68],[135,11,3,.92],[110,9,1,.76],[150,15,0.7,.65]]){
s+='<path d="M-'+r+' -11 C-'+(a*1.15)+' -'+b+' -'+(a*1.43)+' '+(b*1.7)+' 0 '+b+' S'+(a*1.31)+' -'+b+' '+r+' -11" stroke="'+sun+'" stroke-width="'+width+'" stroke-opacity="'+alpha+'" fill="none"/>'
}
s+='</g>';circle(cx-126,cy-54,6,halo,.72);circle(cx+132,cy-57,3.8,sun,.86)
}
for(let j=0;j<27;j++){let x=R()*1100,y=110+R()*73;
path('M'+x+' '+y+'q-40 -4 -62 -3t-46 2l-43 3Z',sun,R()*.21)}
for(let j=0;j<6;j++){let x=cx-70+R()*130,y=cy+25+R()*32;ellipse(x,y,10+R()*30,.65,horizon,.18)}
function pine(x,y,h,c){
 const w=h*(.125+R()*.08);let d='M'+x+' '+(y-h);
 for(let dir of [1,-1]){if(dir==-1)d+='M'+x+' '+(y-h);
 for(let k=0;k<7;k++){let f=(k+1)/8,xx=x+dir*w*(f+.21)*(.72+R()*.32);let yy=(y-h)+h*(.1+f*.86);d+='L'+xx+' '+yy+'l'+(-dir*w*f*.51)+' '+(-h*.046)}
 d+='L'+x+' '+(y-h*.12)+'Z'}
 path(d,c);rect(x-h*.014,y-h*.39,h*.028,h*.4,c)
}
function ridge(points,c,noise,trees=0){
let d='M-10 310';
for(let j=1;j<points.length;j++){let [x1,y1]=points[j-1],[x2,y2]=points[j];for(let x=x1;x<x2;x+=2){
let y=y1+(y2-y1)*(x-x1)/(x2-x1)+Math.sin(x/8)*noise*.34+R()*noise;
d+='L'+x+' '+y.toFixed(1);if(trees&&R()<.68)pine(x,y+4,trees*(.32+R()*.78),c)
}}
path(d+'L1010 310Z',c)}
ridge([[-10,130],[340,118],[470,151],[567,106],[603,149],[650,131],[703,169],[768,153],[819,132],[840,149],[901,89],[970,148],[1010,111]],far,3.7)
ridge([[-10,128],[351,168],[458,113],[558,153],[605,140],[709,192],[798,167],[857,152],[920,124],[1010,169]],mid,4,9)
ridge([[-10,188],[455,123],[520,165],[602,175],[727,212],[840,185],[881,160],[1010,127]],near,4,14)
rect(0,211,1000,90,'url(#water)')
for(let j=0;j<140;j++){
 let y=212+R()*86,x=cx+65*(R()-R())*(1+(y-212)/65),len=3+R()*40;
 ellipse(x,y,len,.35+R()*.45,halo,.12+R()*.41)
}
for(let j=0;j<90;j++)ellipse(R()*1000,213+R()*78,R()*57,.4,glow,.4)
path('M0 177L510 190L620 209L674 215L452 217L598 231L390 244L0 249Z',near)
path('M1000 173L945 190L780 210L772 213L901 216L812 221L1000 221Z',near)
for(let j=0;j<45;j++)pine(380+R()*220,205+R()*6,7+R()*30,near);
for(let j=0;j<26;j++)pine(850+R()*150,209,6+R()*23,near);
ridge([[-10,125],[156,151],[367,168],[515,216],[554,226],[586,248],[646,268],[673,305],[776,317],[842,258],[900,207],[1010,183]],cliff,7,16)
for(let j=0;j<22;j++)pine(350+R()*185,245,30+R()*83,cliff)
for(let j=0;j<12;j++)pine(920+R()*91,224,59+R()*96,cliff)
ridge([[-10,159],[242,163],[449,212],[480,230],[527,251],[602,264],[630,290],[664,308],[730,316],[803,285],[858,242],[942,228],[1010,214]],deep,5)
for(let [x,y,h] of [[470,275,112],[509,267,95],[525,277,87],[556,268,38],[568,291,65],[953,255,141],[974,254,104],[936,250,86],[920,254,82],[908,249,61],[993,267,182]])pine(x,y,h,deep)
if(i===3){
 for(let k=0;k<2;k++) for (let x=500;x<994;x+=17+R()*7){
   const h=27+R()*(Math.abs(x-722)/2+24),w=16+R()*19,y=215+k*8-h,col=k?near:mid;
   rect(x,y,w,h,col);rect(x+7,y-6,w*.42,6,col);
   if (R()<.28) {rect(x+10,y-27,1.5,27,col);circle(x+11,y-27,1.3,sun)}
   for(let u=x+3;u<x+w-2;u+=6)for(let j=y+5;j<y+h-3;j+=7)if(R()>.5)rect(u,j,2.5,2,halo,.3+R()*.66)
   ellipse(x+6,y+h+3,w*.7,1,cliff,.55)
 }
}
if(i===0||i===2){
path('M784 267L792 255L827 238L879 233L938 238L940 299L798 293Z',deep);
s+='<g transform="translate(848 230)">';
path('M-14 10L-7 -39H7L14 10Z',deep);path('M-11 -36H11L9 -31H-9Z',cliff)
rect(-7,-50,14,13,deep);rect(-5.7,-48,11.4,10,'#fff7bc')
path('M-12 -49L0 -59L12 -49Z',deep);rect(-.8,-65,1.6,9,deep);circle(0,-65,1.5,sun)
rect(-1,-48,1.8,12,deep);rect(-2,-22,3,5,'#ffebad');rect(-5,-8,3,4,'#ffdc88')
path('M-6 -48L-139 -70L-148 -36L-6 -39Z','#fff7cb',.2)
circle(0,-43,18,'url(#light)',.46);s+='</g>'
}
if(i===4){
  circle(847,64,26,halo,.77);circle(856,56,25,horizon,.83);
  for (const [x,y,z] of [[576,84,.65],[813,161,.44],[890,102,.36]]){
    s+='<g transform="translate('+x+' '+y+') scale('+z+')">';
    path('M-47 0L-32 34L-24 31L-10 53L-8 42L1 64L17 34L22 40L33 19L54 0Z',near);
    ellipse(2,0,52,7,mid);pine(-20,0,46,near);pine(-4,-2,65,near);pine(20,0,38,near);
    rect(19,5,3,65,halo,.6);rect(16,5,1,55,halo,.5);s+='</g>'
  }
}
if(i===1){
s+='<g transform="translate(830 260)"><path d="M-36 -84L-26 0H-18L-28 -84ZM36 -84L26 0H18L28 -84ZM-52 -89Q0 -81 52 -89L48 -80H-48ZM-42 -71H42V-66H-42Z" fill="'+deep+'"/></g>'}
for(let j=0;j<9;j++){let x=cx-129+R()*119,y=111+R()*44,z=R()+.48;s+='<path d="M-4 0Q-1 0 0 2Q1 0 4 -1" stroke="'+deep+'" stroke-width=".9" transform="translate('+x+' '+y+') scale('+z+')" fill="none"/>'}
if(i===0)rect(0,0,1000,300,'url(#fade)')
s+='</svg>'
png('scene'+i,s, i?1500:2000)
png('thumb'+i,s.replace('width="1000" height="300" viewBox="0 0 1000 300"','width="560" height="300" viewBox="425 0 560 300"'),560)
}
let logo='<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><defs><linearGradient id="m" x2="1" y2="1"><stop stop-color="#befdea"/><stop offset=".65" stop-color="#62e9cc"/><stop offset="1" stop-color="#3bbcd7"/></linearGradient></defs><rect width="64" height="64" rx="19" fill="url(#m)"/><path d="M11 41L26 22L35 30L44 15L55 40L31 49Z" fill="#0d2d38"/><path d="M12 45L31 51L54 44L31 55Z" fill="#185766"/><path d="M19 9L21 15L27 17L21 19L19 25L17 19L11 17L17 15Z" fill="#0d2d38"/></svg>'
png('starisle',logo,192)
const icons={
 all:'M3 3H10V10H3ZM14 3H21V10H14ZM3 14H10V21H3ZM14 14H21V21H14Z',
 heart:'M12 21L3.7 13Q-1 7 4.8 4.1Q9 2.4 12 7Q15 2.4 19.2 4.1Q25 7 20.3 13Z',
 history:'M3 5V10H8M3.3 9.7A9 9 0 1 1 4.7 17M12 7V12L15.5 14.2',
 linux:'M3 4H21V20H3ZM6.5 8L10 11.5L6.5 15M13 15H17',
 wine:'M6 3H18L19 10C19 18 5 18 5 10ZM5.5 9C8 6 13 12 18.6 9M12 16V21M8 21H16',
 proton:'M12 8A4 4 0 1 0 12 16A4 4 0 1 0 12 8M3 18C-2 12 16 -1 21 6S8 25 3 18ZM3 11C-2 2 15 4 21 13S7 21 3 11Z',
 settings:'M10 2H14L15 5L17 6L20 5L22 9L19.6 11V13L22 15L20 19L17 18L15 19L14 22H10L9 19L7 18L4 19L2 15L4.4 13V11L2 9L4 5L7 6L9 5ZM12 8.5A3.5 3.5 0 1 0 12 15.5A3.5 3.5 0 1 0 12 8.5',
 folder:'M2 18V5A1 1 0 0 1 3 4H9L12 7H21A1 1 0 0 1 22 8V18Q22 20 20 20H4Q2 20 2 18ZM2 10H22',
 archive:'M5 2H15L20 7V22H5ZM14 2V8H20M10 3V5M10 8V10M10 13V15M9 16H11V19H9Z',
 file:'M5 2H15L20 7V22H5ZM14 2V8H20M10 11V17L15 14Z',
 play:'M6 3.8Q6 2.7 7 3.4L20 11.3Q21 12 20 12.7L7 20.6Q6 21.3 6 20.2Z',
 tune:'M3 6H8M12 6H21M3 12H14M18 12H21M3 18H6M10 18H21M8 4H12V8H8ZM14 10H18V14H14ZM6 16H10V20H6Z',
 arrow:'M5 19L19 5M7 5H19V17',
 plus:'M12 4V20M4 12H20',
 rocket:'M8 13Q9 4 21 3Q20 15 11 16ZM10 9L6 8L2 13L8 13M15 15L16 19L11 22L11 16M6 16L3 20M8 18L7 21M16 7A1.4 1.4 0 1 0 16 10A1.4 1.4 0 1 0 16 7',
 list:'M3 5H4M3 12H4M3 19H4M9 5H21M9 12H21M9 19H21',
 empty:'M2 16L5 8Q6 5 9 6H15Q18 5 19 8L22 16Q22 21 16 16H8Q2 21 2 16ZM7 10V14M5 12H9M15 12H15.2M17 10H17.2'
}
let colors=['#a2b2c5','#72edd2','#092724','#ae9aff','#83bcfe','#f381a4','#e7edf8']
let ss='<svg xmlns="http://www.w3.org/2000/svg" width="'+Object.keys(icons).length*64+'" height="'+colors.length*64+'">'
colors.forEach((c,j)=>Object.entries(icons).forEach(([key,p],i)=>ss+='<g transform="translate('+(i*64+2)+' '+(j*64+2)+') scale(2.5)"><path d="'+p+'" stroke-width="1.7" stroke="'+c+'" stroke-linecap="round" stroke-linejoin="round" fill="'+(key=='play'||key=='heart'&&j==5?c:'none')+'"/></g>'))
png('icons',ss+'</svg>',Object.keys(icons).length*64)
writeFileSync('src/icons.rs','pub const NAMES:&[&str]=&'+JSON.stringify(Object.keys(icons))+';\n')
