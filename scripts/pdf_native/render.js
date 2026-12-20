// Render-only check; never treat syntax success as a semantic score.
const katex = require(process.argv[2]);
const fs = require('node:fs');
const formulas = JSON.parse(fs.readFileSync(0, 'utf8'));
const result = formulas.map(s => {
  try {
    katex.renderToString(s,{displayMode:true,strict:'error',throwOnError:true,
      trust:false,maxExpand:200,maxSize:25});
    return null;
  } catch(e) {return e.message.substring(0,160);}
});
process.stdout.write(JSON.stringify(result));
