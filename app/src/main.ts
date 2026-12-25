import './app.css';
import './design-system.css';
import App from './App.svelte';

const target = document.getElementById('app');
if (!target) {
    throw new Error('no #app mount point');
}

document.addEventListener('contextmenu', (e) => {
    const el = e.target instanceof Element ? e.target : null;
    if (!el?.closest('input, textarea, [contenteditable="true"]')) e.preventDefault();
});
const app = new App({ target });

export default app;