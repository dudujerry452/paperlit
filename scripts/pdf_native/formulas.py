"""Use the native math alphabet and geometry before resorting to recognition."""
import re
from statistics import median
from collections import Counter
from .layout import Glyph, lexical, bounds

SYMBOLS=dict(zip('αβγδεζηθικλμνξοπρςστυφχψω',
    'alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi o pi rho varsigma sigma tau upsilon phi chi psi omega'.split()))
SYMBOLS.update(dict(zip('ΓΔΘΛΞΠΣΦΨΩ∫∑∞∏∈∇∂≈∼≃≤≥≠≡→↦⋯…·×⊗∝∧∨∩∪∀∃∥±∴',
    'Gamma Delta Theta Lambda Xi Pi Sigma Phi Psi Omega int sum infty prod in nabla partial approx sim simeq le ge ne equiv to mapsto cdots ldots cdot times otimes propto land lor cap cup forall exists vert pm therefore'.split())))
SYMBOLS.update({'∇':'nabla','√':'sqrt','′':'prime','∅':'emptyset','ℓ':'ell'})
def symbol(c):
    special={'∆':r'\Delta ','⊤':r'\top ','⟨':r'\langle ','⟩':r'\rangle ','∬':r'\iint ','∭':r'\iiint ','︁':'','︀':'','¯':'@bar@'}
    if c.font=='synthetic':return c.s
    if c.s in special:return special[c.s]
    if c.font=='LinLibertineTZ' and c.s.isalpha():return r'\mathbf{'+c.s+'}'
    if c.font=='LibertineMathBMI' and lexical(c.s) in SYMBOLS:return '\\boldsymbol{\\'+SYMBOLS[lexical(c.s)]+'}'
    if c.font=='txexs' and c.s in '\x00\x01\x14\x15\x1c\x1d':
        return {'\x00':'(', '\x01':')','\x14':'[','\x15':']','\x1c':r'\langle ','\x1d':r'\rangle '}[c.s]
    if c.font=='txexs' and c.s=='!':return ')'
    if c.font=='txexs' and c.s in 'DE':return r'\langle ' if c.s=='D' else r'\rangle '
    if c.font=='txexs' and c.s in '"#':return '[' if c.s=='"' else ']'
    s=lexical(c.s)
    if s in SYMBOLS: return '\\'+SYMBOLS[s]+' ' if s!='ο' else 'o'
    if s in '{}%&#_$':return '\\'+s
    if s=='−':return '-'
    if s=='≔':return ':='
    if s=='∣':return '|'
    if s in ['“','”']:return '"'
    if not s.isprintable() or s=='�':return '?'
    return s

def expr(chars,axis,size,bars,depth=0):
    """Consume fraction/stack nodes first; attach small glyphs to the preceding base."""
    if not chars:return ''
    if depth>5:return '?'
    pending=sorted(chars,key=lambda c:c.l)
    nodes=[]
    def nested(cs,subbars=()):
        if not cs:return ''
        largest=max(c.size for c in cs)
        base=median(c.y for c in cs if c.size>.91*largest)
        # TeX reaches a minimum type size; scripts inside a script then shift without shrinking.
        if largest<6 and len(cs)>1:
            if max(c.y for c in cs)-min(c.y for c in cs)>.14*largest:
                base=cs[0].y
                cs=[c._replace(size=.8*largest) if abs(c.y-base)>.14*largest else c for c in cs]
        return expr(cs,base,largest,subbars,depth+1)
    # Extensible matrix delimiters from the txexs math font. Split by baselines and inter-cell gaps.
    for opening in [c for c in chars if c.s=='h' and c.font=='txexs']:
        closing=next((c for c in pending if c.s=='i' and c.font=='txexs' and c.l>opening.l),None)
        if not closing:continue
        interior=[c for c in pending if opening.l<c.l<closing.l]
        if not interior:continue
        from .layout import buckets
        rows=buckets([c for c in interior if c.size>.7*size],.23*size)
        if len(rows)<2:continue
        for c in interior:
            if c.size<=size*.7:
                min(rows,key=lambda a:abs(a[0].y-c.y)).append(c)
        matrix=[]
        for row in rows:
            cells=[[]]
            for c in sorted(row,key=lambda a:a.l):
                if cells[-1] and c.l-cells[-1][-1].r>size*.34: cells.append([])
                cells[-1].append(c)
            matrix.append(' & '.join(nested(cell) for cell in cells))
        value=r'\begin{bmatrix}'+r' \\ '.join(matrix)+r'\end{bmatrix}'
        nodes.append((opening.l,axis,size,value))
        pending=[c for c in pending if c not in interior+[opening,closing]]
    # A radical owns glyphs beneath its roof; a wide accent owns the paired arguments.
    for op in list(pending):
        if op not in pending:continue
        if op.s=='√':
            roof=next((b for b in bars if abs(b[0]-op.r)<size*.4 and abs(b[2]-op.t)<.35*size),None)
            if not roof:continue
            # A radical inside a fraction must be parsed after the fraction split.
            if any(l<op.l and r>=roof[1] and abs(y-(axis-size*.26))<.26*size for l,r,y in bars):continue
            group=[c for c in pending if op.l<c.l and (c.r+c.l)/2<roof[1] and c.s!='︁']
            if not group:continue
            nodes.append((op.l,axis,size,r'\sqrt{'+nested(group)+'}'))
        elif op.s=='\x9c' and op.font=='txexs':
            left=next((c for c in pending if c.s=='(' and abs(c.l-op.l)<.5*size),None)
            if not left:continue
            right=next((c for c in pending if c.s==')' and c.l>left.l),None)
            if not right:continue
            group=[c for c in pending if left.l<=c.l<=right.l and c!=op]
            nodes.append((left.l,axis,size,r'\widehat{'+nested(group)+'}'))
        else:continue
        pending=[c for c in pending if c!=op and c not in group and c.s!='︁']
    # A child fraction belongs to its numerator/denominator, not the outer script.
    for l,r,y in bars:
        if any(a<l and r<b and abs(z-(axis-size*.26))<size*.26 for a,b,z in bars):continue
        if r-l>size*2.5 or not size*.42<axis-y<size*1.68:continue
        tiny=[c for c in pending if l-.15<=(c.l+c.r)/2<=r+.15 and c.size<.88*size and c.t<axis-.4*size]
        above=[c for c in tiny if (c.t+c.b)/2<y]
        below=[c for c in tiny if c not in above]
        if above and below:
            nodes.append((l,axis-.5*size,.81*size,r'\frac{'+nested(above)+'}{'+nested(below)+'}'))
            pending=[c for c in pending if c not in tiny]
    # A horizontal stroke with material on both sides is a fraction rule.
    for l,r,y in sorted(bars,key=lambda b:-b[1]+b[0]):
        if abs(y-(axis-size*.26))>size*.26:continue
        span=[c for c in pending if l-.2<=(c.l+c.r)/2<=r+.2]
        top=[c for c in span if (c.t+c.b)/2<y]
        bottom=[c for c in span if c not in top]
        if not top or not bottom:continue
        inside=[b for b in bars if l-.1<=b[0] and b[1]<=r+.1 and abs(b[2]-y)>.7]
        def side(cs):
            roots=[c for c in cs if c.s=='√']
            if roots and min(cs,key=lambda c:c.l).s=='√':
                return r'\sqrt{'+nested([c for c in cs if c.s!='√'])+'}'
            return nested(cs,inside)
        nodes.append((l,axis,size,r'\frac{'+side(top)+'}{'+side(bottom)+'}'))
        pending=[c for c in pending if c not in span]
    # Stacked binomial with no rule. PDF math fonts sometimes use control slots.
    for op in list(pending):
        if op.s!='\x12' or op not in pending:continue
        close=next((c for c in pending if c.s=='\x13' and c.l>op.l),None)
        if not close:continue
        cs=[c for c in pending if op.l<c.l<close.l]
        a=[c for c in cs if c.y<axis-1]
        b=[c for c in cs if c.y>axis+1]
        if a and b:
            nodes.append((op.l,axis,size,r'\binom{'+nested(a)+'}{'+nested(b)+'}'))
            pending=[c for c in pending if c not in cs+[op,close]]
    # Limits may sit directly underneath the letters of an operator.
    letters=[c for c in pending if abs(c.y-axis)<.2*size and c.size>.87*size]
    for i in range(len(letters)-2):
        token=letters[i:i+3]
        if ''.join(c.s for c in token)!='lim':continue
        limit=[c for c in pending if token[0].l-size*.6<c.l<token[-1].r+.6*size and c.y>axis+.36*size and c.size<.9*size]
        if not any(c.s=='→' for c in limit):continue
        nodes.append((token[0].l,axis,size,r'\lim_{'+nested(limit)+'}'))
        pending=[c for c in pending if c not in token+limit]
    # Large operators and their limits can occupy overlapping x positions.
    for op in list(pending):
        if op.s not in '∑∫∏∬∭Õ|' or op not in pending:continue
        boundary=min([c.l for c in pending if c.l>op.l+1 and c.size>=.87*size and abs(c.y-axis)<.25*size]+
                     [x for x,_,_,_ in nodes if x>op.l]+[op.r+size*1.35])
        boundary=min([boundary]+[c.l for c in pending if c.l>op.l+1 and c.s in '∫∬∭∑Õ'])
        limits=[c for c in pending if c!=op and op.l-size*.48<=c.l<boundary-.1 and
                abs(c.y-axis)>size*.44 and c.size<.92*size]
        if op.s in '∫∬∭' and any(c.s=='G' for c in limits):
            stop=min([c.l for c in pending if c.l>op.r and abs(c.y-axis)<size*.24 and c.size>=.90*size]+[op.r+size*7])
            limits=[c for c in pending if op.l<c.l<stop+size*.35 and c.y>axis+.55*size and c.size<size*.92]
        if op.s=='|':
            limits=[c for c in pending if op.l<c.l<op.l+.9*size and abs(c.y-axis)>.68*size]
            if not any(c.y>axis for c in limits) or not any(c.y<axis for c in limits):continue
        low=[c for c in limits if c.y>axis]
        high=[c for c in limits if c.y<axis]
        value=symbol(op)
        if low:value+='_{'+nested(low)+'}'
        if high:value+='^{'+nested(high)+'}'
        nodes.append((op.l,axis,size,value))
        pending=[c for c in pending if c not in limits+[op]]
    nodes.extend((c.l,c.y,c.size,symbol(c)) for c in pending)
    out=[]
    # Attach interleaved lower/upper runs to the same base, not to each other.
    flat=[]
    for x,y,sz,t in sorted(nodes):
        if t==r'\prime ' and flat and flat[-1][1] and sz<.7*size:
            flat[-1][1].append((flat[-1][1][-1][0]-.3*size,sz,t))
        elif sz<size*.91 and abs(y-axis)>size*.105:
            if not flat:flat.append(['',[],[]])
            flat[-1][1 if y>axis else 2].append((y,sz,t))
        else:
            flat.append([t,[],[]])
    def script(run):
        if not run:return ''
        top=max(z for _,z,_ in run)
        parent=median(y for y,z,_ in run if z>.92*top)
        s=''
        mode=None
        for i,(y,z,t) in enumerate(run):
            if (i and t.isascii() and t.isalpha() and z<6 and run[i-1][2].startswith(r'\mathbf')
                    and y>run[i-1][0]+.13*z):
                s+='_{'+t+'}'
                continue
            kind=('_' if y>parent else '^') if z<top*.89 and abs(y-parent)>.09*top else None
            if mode!=kind:
                if mode:s+='}'
                if kind:s+=kind+'{'
                mode=kind
            s+=t
        return s+('}' if mode else '')
    for t,down,up in flat:
        out.append(t)
        if down:out.append('_{'+script(down)+'}')
        if up:out.append('^{'+script(up)+'}')
    value=''.join(out)
    value=re.sub(r'(\\[A-Za-z]+|[a-zA-Z])\s*@bar@',lambda m:r'\bar{'+m[1]+'}',value)
    value=re.sub(r'[\uf8f0-\uf8ff]+','',value)
    value=value.replace('wherehead',r'\text{where }head')
    return format_math(value)

def format_math(value):
    value=re.sub(r'(?<![a-zA-Z\\])(sin|cos|tan|ln|log|exp|max|min|lim)(?=[(0-9\\]|$)',r'\\\1 ',value)
    value=re.sub(r'(?<![a-zA-Z\\])([A-Za-z]{3,})(?=\()',r'\\operatorname{\1}',value)
    return value.strip().replace(',with',r',\quad\text{with}')

def valid(s):
    if not s or len(s)>1300 or any(ch in s for ch in ['$', '\n','\x00','�']):return False
    depth=0
    for t in re.sub(r'\\[{}]','',s):
        if t=='{':depth+=1
        if t=='}':depth-=1
        if depth<0:return False
    if r'\begin{bmatrix}' in s and s.count(r'\begin{bmatrix}')==s.count(r'\end{bmatrix}'):
        s=s.replace(r'\begin{bmatrix}','').replace(r'\end{bmatrix}','').replace('&','')
    if s.count(r'\begin{cases}')==s.count(r'\end{cases}'):
        s=s.replace(r'\begin{cases}','').replace(r'\end{cases}','')
    if depth or re.search(r'\\(?:begin|end|input|include|write|href|def|newcommand)\b|(?<!\\)[&%#]|\\sqrt\s*(?!\s)\Z',s):return False
    return True

def native(group,bars,body):
    cs=[Glyph(*a) for a in group['glyphs']]
    l,t,r,b=group['box']
    subset=[a for a in bars if t<a[2]<b and a[0]>=l-4 and a[1]<=r+4]
    y=group['y']
    # A single formula number may be vertically centered across two lines.
    bases=Counter(round(c.y,1) for c in cs if c.size>=.9*body)
    lower=next((z for z,hits in bases.most_common() if z>y+body*2.02 and hits>=4 and abs(z-y)<body*5 and any(abs(c.y-z)<.3 and c.size>=.9*body and c.s in '+−-=,∫' for c in cs)),None)
    brace=next((c for c in cs if c.s=='(' and c.font=='txexs' and c.y<y-body),None)
    pieces=[c for c in cs if '\uf8f0'<=c.s<='\uf8ff']
    cases=next((c for c in cs if c.font=='txexs' and c.s in ('\x1a','(') and 'if' in ''.join(v.s for v in sorted(cs,key=lambda v:v.l))),None)
    if cases and all(any(c.l>cases.l and c.size>.9*body and c.font!='txexs' and (c.t+c.b-2*(y-.25*body))*sign>0 for c in cs) for sign in (-1,1)):
        left=[c for c in cs if c.l<cases.l]
        terms=[]
        for sign in (-1,1):
            def row_y(c):
                if c.s=='′':
                    prev=[v for v in cs if v.l<c.l and c.l-v.r<2 and 0<v.y-c.y<body*.55]
                    if prev:c=max(prev,key=lambda v:v.l)
                return (c.t+c.b)/2
            row=[c for c in cs if c.l>cases.l and (row_y(c)-(y-.25*body))*sign>0]
            base=median(c.y for c in row if c.size>.9*body and c.font!='txexs')
            term=expr(row,base,body,[v for v in subset if abs(v[2]-base)<.55*body])
            term=term.replace('if',r'\quad\text{if }').replace('onsurface',r'\text{ on surface}').replace('inmedia',r'\text{ in media}')
            terms.append(term)
        result=expr(left,y,body,[])+r'\begin{cases}'+r' \\ '.join(terms)+r'\end{cases}'
    elif pieces:
        from .layout import buckets
        lbrace=min(c.l for c in pieces)
        lhs=[c for c in cs if c.l<lbrace-1]
        rhs=[c for c in cs if c.l>lbrace+4]
        rows=buckets([c for c in rhs if c.size>.91*body],.18*body)
        for c in rhs:
            if c.size<=.91*body and rows:
                min(rows,key=lambda r:abs(r[0].y-c.y)).append(c)
        terms=[]
        for row in rows:
            row.sort(key=lambda c:c.l)
            pivot=next((i for i in range(1,len(row)) if row[i].l-row[i-1].r>body),len(row))
            base=median(c.y for c in row)
            terms.append(expr(row[:pivot],base,body,subset)+r'\quad '+expr(row[pivot:],base,body,subset))
        result=expr(lhs,y,body,subset)+r'\begin{cases}'+r' \\ '.join(terms)+r'\end{cases}'
    elif brace and any(c.s=='∀' for c in cs) and any(c.y>y+.55*body for c in cs):
        left=[c for c in cs if c.l<brace.l]
        a=[c for c in cs if c.l>brace.l and c.y<y-1]
        d=[c for c in cs if c.l>brace.l and c.y>y+1]
        def case(row):
            if not row:return '?'
            z=median(c.y for c in row)
            return expr(row,z,body,subset).replace('otherwise',r'\text{otherwise}')
        result=expr(left,y,body,subset)+r'\begin{cases}'+case(a)+r' \\ '+case(d)+r'\end{cases}'
    elif lower:
        cut=(y+lower)/2
        if any(b[2]<y-body for b in subset):cut=y+body*1.2
        if lower-y<2.9*body:cut=y+.72*body
        first=[c for c in cs if c.y<cut]
        rest=[c for c in cs if c.y>=cut]
        # A horizontal brace is made of four font slots. Its annotation sits below the main line.
        marks=sorted([c for c in rest if c.font=='txexs' and c.s in '|{z}'],key=lambda c:c.l)
        if ''.join(c.s for c in marks)=='|{z}':
            a,b=marks[0].l,marks[-1].r
            note=[c for c in rest if c.y>marks[0].y+body*.5]
            rest=[c for c in rest if c not in marks+note]
            span=[c for c in rest if a-1<=c.l<b]
            if span and note:
                suffix=r'\underbrace{'+expr(span,lower,body,[])+r'}_{'+expr(note,median(c.y for c in note),max(c.size for c in note),[])+'}'
                rest=[c for c in rest if c not in span]+[Glyph(suffix,a,lower-1,b,lower,lower,body,'synthetic',False)]
        result=expr(first,y,body,subset)+expr(rest,lower,body,subset)
    else:
        result=expr(cs,y,body,subset)
    if any(c.s=='!' and c.font=='txexs' for c in cs) and result.count(')')==result.count('(')+1:
        # Opening delimiter sometimes maps to a PDF space; use the matching tall close.
        result=result.replace(r'\Gamma ',r'\Gamma (',1)
    issues=[]
    if not valid(result):issues.append('syntax')
    if b-t>body*3.5: issues.append('multiline')
    if any(c.s in ['�','\x16','\x17'] or (c.s=='\x00' and c.font!='txexs') for c in cs):issues.append('font')
    if result.count('(')!=result.count(')') or result.count('[')!=result.count(']'):issues.append('delimiters')
    if any(ord(c)>126 for c in result) or re.search(r'\\sqrt(?!\s*\{)|\?\w|(?<!\\)"',result):issues.append('symbols')
    if re.search(r'\}([_^])\{[^{}]*\}\1\{',result):issues.append('syntax')
    if result.endswith('=') or '?' in result[:-1] or '@bar@' in result:issues.append('incomplete')
    if result.count('=')>3 or len(re.sub(r'\\(?:mathbf|boldsymbol)\{([^{}]+)\}',r'\1',result))>180:issues.append('complex')
    return result,issues
