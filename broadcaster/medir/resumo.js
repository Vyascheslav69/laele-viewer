// shortcut: supõe medições de 30 s (o padrão de rodar.ps1).
// Tabela dos resultados (medir/resultados.jsonl). Uso: node medir/resumo.js [rótulo...]
const fs = require('fs');
const path = require('path');
const want = process.argv.slice(2);
const rows = fs.readFileSync(path.join(__dirname, 'resultados.jsonl'), 'utf8').trim().split('\n').map((l) => JSON.parse(l))
  .filter((r) => !want.length || want.includes(r.rotulo));
console.log('rótulo | pedido | CPU % (máx) | GPU % | codif. GPU % | memória MB | atraso p50/p95 ms | até enviar ms | quadros novos/s | perdidos (sem imagem nova)');
for (const r of rows) {
  console.log([r.rotulo, r.pedido, `${r.cpuPct.media} (${r.cpuPct.max})`, r.gpuPct.media, r.codificadorGpuPct.media, r.memoriaMB.media,
    `${r.atrasoMs.p50}/${r.atrasoMs.p95}`, r.etapasMs?.ateEnviar ?? '-', (r.quadrosDistintos / 30).toFixed(1), Math.max(0, Number(r.pedido.split('p')[1]) * 30 - r.quadrosDistintos)].join(' | '));
}
