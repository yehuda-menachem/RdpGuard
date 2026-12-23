// Shared by the three mock-ups: line icons (one 1.6 stroke), the window frame, the nav.
const P={
home:'M4 11 12 4l8 7v8.5a.5.5 0 0 1-.5.5H15v-6H9v6H4.5a.5.5 0 0 1-.5-.5z',
list:'M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01',
users:'M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM2.5 20c0-3.6 2.9-6 6.5-6s6.500 2.400 6.500 6M16 4.300a3.500 3.500 0 0 1 0 6.400M18 14.600c2.100.8 3.500 2.700 3.500 5.400',
ban:'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM5.700 5.700l12.600 12.600',
server:'M4 4h16v6.500H4zM4 13.500h16V20H4zM7.500 7.250h.01M7.500 16.750h.01M11 7.250h5.500M11 16.750h5.500',
remote:'M3 5h18v11H3zM8.500 20h7M12 16v4',
gear:'M4 7h9M17 7h3M4 17h3M11 17h9M15 9.200a2.200 2.200 0 1 0 0-4.400 2.200 2.200 0 0 0 0 4.400zM9 19.200a2.200 2.200 0 1 0 0-4.400 2.200 2.200 0 0 0 0 4.400z',
pulse:'M3 12h4l3-7 4 14 3-7h4',
log:'M6 3h8.500L19 7.500V21H6zM14 3v5h5M9 12.500h6.500M9 16.500h6.500',
lock:'M5.500 10.500h13V20h-13zM8 10.500V8a4 4 0 0 1 8 0v2.500',
unlock:'M5.500 10.500h13V20h-13zM8 10.500V8a4 4 0 0 1 7.700-1.500',
shield:'M12 3l7.500 2.800v5.700c0 4.700-3.200 7.900-7.500 9.500-4.300-1.600-7.500-4.800-7.500-9.500V5.800z',
check:'M5 12.500l4.500 4.500L19 7.500',back:'M14.500 6l-6 6 6 6',down:'M6 9.500l6 6 6-6',globe:'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c5 5.500 5 12.500 0 18-5-5.500-5-12.500 0-18z',
net:'M9.500 4h5v5h-5zM3.500 15h5v5h-5zM15.500 15h5v5h-5zM12 9v3M6 15v-3h12v3'};
const ic=(n,s=18,w=1.6)=>`<svg class="ic" width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round"><path d="${P[n]}"/></svg>`;
const caps=`<div class="caps"><svg width="11" height="11"><path d="M0 5.500h11" stroke="currentColor"/></svg><svg width="11" height="11"><path d="M.5.5h10v10H.5z" fill="none" stroke="currentColor"/></svg><svg width="11" height="11"><path d="M0 0l11 11M11 0L0 11" stroke="currentColor"/></svg></div>`;
const NAV=[['home','ראשי'],['list','כתובות מורשות'],['ban','חסימות','2'],['users','מחוברים','2'],null,['server','שרת RDP'],['remote','מחשב מרוחק'],null,['gear','הגדרות'],['pulse','בדיקת תקינות'],['log','יומנים']];
const nav=(heads)=>NAV.map((n,i)=>n?`<a class="${i?'':'on'}">${ic(n[0])}<span>${n[1]}</span>${n[2]?`<b>${n[2]}</b>`:''}</a>`:heads?`<h6>${heads.shift()}</h6>`:'<hr>').join('');
const ip=s=>`<bdi dir="ltr" class="ip">${s}</bdi>`;
