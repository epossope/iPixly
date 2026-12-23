export type LanInterface = { ip:string; label:string; kind:string };
export type ConnectionPlan = {kind:'ready';ip:string;announce:boolean}|{kind:'choose';options:LanInterface[]}|{kind:'unavailable';message:string};

function privateIpv4(ip:string):boolean {
    const parts=ip.split('.');
    if(parts.length!==4||parts.some(p=>! /^(0|[1-9]\d{0,2})$/.test(p)||Number(p)>255))return false;
    const [a,b]=parts.map(Number);
    return a===10||(a===172&&b>=16&&b<=31)||(a===192&&b===168);
}

/** Pure decision over a fresh result from native localsend_interfaces.
 * The native command independently verifies hardware/IP/network identity and
 * prompts for consent before any actual listener; this helper never opens one.
 * Automatic selection is permitted only for exactly one verified address.
 */
export function planConnection(rows:LanInterface[],selectedIp:string,manualIp:string|null,announce:boolean):ConnectionPlan {
    const candidates=rows.filter(row=>privateIpv4(row.ip)&&['Wi-Fi','Ethernet'].includes(row.kind));
    const unique=candidates.filter(row=>candidates.filter(other=>other.ip===row.ip).length===1);
    if(manualIp!==null){
        const ip=manualIp.trim();
        if(unique.some(row=>row.ip===ip))return {kind:'ready',ip,announce:false};
        return {kind:'unavailable',message:'Введите частный IPv4 именно этого компьютера из списка физических сетевых адаптеров.'};
    }
    if(rows.length===1&&unique.length===1&&(!selectedIp||selectedIp===unique[0].ip))return {kind:'ready',ip:unique[0].ip,announce};
    if(unique.some(row=>row.ip===selectedIp))return {kind:'ready',ip:selectedIp,announce};
    if(unique.length)return {kind:'choose',options:unique};
    return {kind:'unavailable',message:'Не найден подходящий Wi-Fi или Ethernet. Подключите компьютер к домашней сети и повторите.'};
}
