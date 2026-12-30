// Cross-multiply totals so exact matches and tolerance boundaries don't depend on rounding.
function workGap(a,b,key,tolerance) {
  if (!a.work.has(key) || !b.work.has(key)) return null;
  const x = a.work.get(key)*BigInt(b.n), y = b.work.get(key)*BigInt(a.n);
  const high = x > y ? x : y;
  const diff = x > y ? x-y : y-x;
  return {
    pct: high ? 100*Number(diff)/Number(high) : 0,
    ok: 100n*diff <= high*BigInt(tolerance)
  };
}

// A follows the pin, B follows the timeline. Cache totals only while comparing.
function selectionPanel() {
  let a, b;
  const required = new Set();
  const view = $('pairView');

  function summarize(s) {
    if (s.work) return;
    s.work = new Map();
    for (const [key,series] of Object.entries(s.game.counters)) {
      let sum = 0n;
      for (let i=s.start; i<=s.end; i++) sum += BigInt(series[i]);
      s.work.set(key,sum);
    }
  }
  function card(id,label,s) {
    const track = element('div','','track');
    const bar = element('div','');
    bar.style.width = 100*s.mean/Math.max(a.mean,b.mean)+'%';
    track.append(bar);
    $(id).replaceChildren(element('strong',label+' · '+s.game.name),
      element('div',`Frames ${integer(s.game.first+s.start)}–${integer(s.game.first+s.end)} · ${integer(s.n)} frames`,'meta'),
      track,element('div',`Mean ${time(s.mean)} · P95 ${time(s.p95)}`));
  }
  function compare() {
    view.hidden = !a;
    $('pinA').textContent = a ? 'Replace A with selection' : 'Pin selection as A';
    if (!a) return;
    summarize(a);
    summarize(b);
    card('pairA','A · pinned',a);
    card('pairB','B · selected',b);
    const overlaps = a.game === b.game && a.start <= b.end && b.start <= a.end;
    const delta = b.mean-a.mean;
    $('pairDelta').textContent = 'B − A · '+(delta < 0 ? '−' : '+')+time(Math.abs(delta))+
      '/frame ('+percent(100*delta/a.mean)+')'+(overlaps ? ' · Overlapping frames' : '');
    $('pairWork').hidden = !a.work.size && !b.work.size && !required.size;
    counters();
    refreshRatios();
  }
  function gap(key) {
    return workGap(a,b,key,parseInt($('pairTolerance').value,10));
  }
  function status() {
    let matched = 0;
    for (const key of required) if (gap(key)?.ok) matched++;
    $('pairStatus').textContent = required.size ? matched+' / '+required.size+' constraints met' : 'No matching constraints';
  }
  function counters() {
    const table = $('pairTable');
    table.replaceChildren();
    row(table,['Counter','A / frame','B / frame','Gap','Require'],'th');
    const keys = new Set([...required,...a.work.keys(),...b.work.keys()]);
    const mean = (s,k) => s.work.has(k) ? quantity(Number(s.work.get(k))/s.n) : 'missing';
    let shown = 0;
    for (const key of keys) {
      if (!required.has(key) && !matches(key,'pairSearch')) continue;
      if (++shown > 200 && !required.has(key)) {
        empty(table,5,'Filter to see more counters.');
        break;
      }
      const g = gap(key);
      const check = element('button','');
      check.setAttribute('aria-label','Require '+key);
      function mark() {
        const active = required.has(key);
        check.setAttribute('aria-pressed',String(active));
        check.textContent = !active ? 'Add' : g?.ok ? 'Met' : 'Unmet';
      }
      mark();
      check.onclick = () => {
        if (required.has(key)) required.delete(key);
        else required.add(key);
        mark();
        status();
      };
      row(table,[b.work.has(key) ? link(key,()=>overlay(key)) : key,mean(a,key),mean(b,key),
        g ? quantity(g.pct)+'%' : '—',check]);
    }
    if (!shown) empty(table,5,'No matching counters.');
    status();
  }
  function refreshRatios() {
    if (!a) return;
    const table = $('pairRatioTable');
    table.replaceChildren();
    row(table,['Ratio of totals','A','B'],'th');
    const seen = new Set();
    function add(n,d) {
      const label = n+' / '+d;
      if (seen.has(label)) return;
      seen.add(label);
      const rate = s => s.work.has(n) && s.work.has(d) ? quotient(s.work.get(n),s.work.get(d)) : 'missing';
      row(table,[label,rate(a),rate(b)]);
    }
    if (!$('customRatio').hidden) add($('numerator').value,$('denominator').value);
    for (const s of [a,b]) {
      for (const r of s.game.workload?.ratios ?? []) add(r.numerator,r.denominator);
    }
    $('pairRates').hidden = !seen.size;
  }
  $('pinA').onclick = () => { a = b; compare(); };
  $('clearA').onclick = () => {
    a = null;
    required.clear();
    $('pairSearch').value = '';
    compare();
  };
  $('swapAB').onclick = () => {
    const previous = a;
    a = b;
    if (previous.game !== game) showRoute(previous.game);
    select(previous.start,previous.end);
  };
  $('pairSearch').oninput = $('pairTolerance').onchange = counters;
  return {
    update(timing) {
      b = {game,start,end,n:end-start+1,...timing};
      compare();
    },
    refreshRatios
  };
}
