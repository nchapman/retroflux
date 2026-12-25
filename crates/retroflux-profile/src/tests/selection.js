// From this crate: (tail -n +1 -q src/selection.js src/tests/selection.js) | node
function sample(n,count) {
  return {n,work:new Map(count == null ? [] : [['pixels',count]])};
}
function check(a,b,tolerance,expected) {
  for (const [left,right] of [[a,b],[b,a]]) {
    const result = workGap(left,right,'pixels',tolerance);
    if (JSON.stringify(result) !== JSON.stringify(expected)) {
      throw Error('Unexpected work gap: '+JSON.stringify(result));
    }
  }
}
check(sample(1,0n),sample(2,0n),0,{pct:0,ok:true});
check(sample(1,0n),sample(2,null),10,null);
check(sample(1,0n),sample(2,1n),20,{pct:100,ok:false});
check(sample(3,30n),sample(2,18n),10,{pct:10,ok:true});
check(sample(3,30n),sample(2,18n),5,{pct:10,ok:false});
check(sample(6,2n),sample(3,1n),0,{pct:0,ok:true});
const large = 10n**18n;
check(sample(200,large),sample(200,large-1n),0,{pct:1e-16,ok:false});
