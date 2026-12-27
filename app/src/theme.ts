import {readPreference} from "./preferences";
export type ThemeChoice='light'|'dark';
export const THEME_KEY='ipixly-theme-preference';
export function parseTheme(value:unknown):ThemeChoice{return value==='light'?'light':'dark'}
export function readTheme():ThemeChoice{
    try{return parseTheme(readPreference(THEME_KEY,window.localStorage))}catch{return 'dark'}
}
export function persistTheme(choice:ThemeChoice){
    try{window.localStorage.setItem(THEME_KEY,choice)}catch{/* preference remains active for this session */}
}
export function applyTheme(choice:ThemeChoice):ThemeChoice{
    document.documentElement.dataset.theme=choice;
    document.documentElement.style.colorScheme=choice;
    return choice;
}