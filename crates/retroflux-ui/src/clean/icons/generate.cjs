// Run `node generate.cjs` after `npm ci` in tools/menu-studio. Requires
// rsvg-convert and ImageMagick. Lucide React 1.95.0: see LUCIDE-LICENSE.txt.
const { execFileSync } = require('node:child_process');
const { readFileSync, writeFileSync } = require('node:fs');
const { createRequire } = require('node:module');
const studio = createRequire(`${__dirname}/../../../../../tools/menu-studio/package.json`);
const { createElement } = studio('react');
const { renderToStaticMarkup } = studio('react-dom/server');
const lucide = studio('lucide-react');

const controls = readFileSync(studio.resolve('./src/Controls.tsx'), 'utf8');
const cartridge = controls.match(/function Cartridge\(\)[^]*?(<svg[^]*?<\/svg>)/)[1]
  .replace('<svg', '<svg xmlns="http://www.w3.org/2000/svg" stroke-width="1.9"')
  .replace('strokeLinecap', 'stroke-linecap').replace('strokeLinejoin', 'stroke-linejoin');

const names = {
  Load: 'FolderOpen', Settings: 'Settings2', Gear: 'Settings', Reset: 'RotateCcw', Quit: 'LogOut',
  Controller: 'Gamepad2', Back: 'ChevronLeft', Chevron: 'ChevronRight', Volume: 'Volume2',
  Display: 'Monitor', Sliders: 'SlidersHorizontal', Disc: 'Disc3', Grid: 'LayoutGrid',
};
const source = readFileSync(`${__dirname}/../icons.rs`, 'utf8');
const variants = source.match(/icons!\s*\{([^}]+)\}/)[1].match(/\w+/g);
for (const name of variants) {
  const input = name === 'Cartridge' ? cartridge : renderToStaticMarkup(
    createElement(lucide[names[name] ?? name], { strokeWidth: name === 'Check' ? 2.5 : 1.9 }),
  );
  const png = execFileSync('rsvg-convert', ['-w', '64', '-h', '64'], { input });
  const alpha = execFileSync('magick', ['png:-', '-alpha', 'extract', '-depth', '8', 'gray:-'], { input: png });
  if (alpha.length !== 4096 || !alpha.includes(255) || !alpha.includes(0)) throw Error(name);
  writeFileSync(`${__dirname}/${name}.a8`, alpha);
}
