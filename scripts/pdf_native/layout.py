"""Detect columns and display equations from glyph coordinates, without a layout model."""
from collections import Counter, namedtuple
from statistics import median
import math, re, unicodedata as ud

Glyph=namedtuple('Glyph','s l t r b y size font space')
CJK=r'[\u3400-\u9fff]'
def lexical(s):
    return ud.normalize('NFKC',s.replace('\x02','\xad')).translate(str.maketrans(
        {'\x10':'(', '\x11':')','\x12':'(', '\x13':')','Õ':'∑','∫':'∫'}))

def clean(s):
    return re.sub(r'[\x00-\x1f\x7f]','',s.replace('\x02','\xad'))

def buckets(chars,tolerance):
    rows=[]
    for c in sorted(chars,key=lambda c:c.y):
        if not rows or c.y-rows[-1][0].y>tolerance:rows.append([])
        rows[-1].append(c)
    return [sorted(row,key=lambda c:c.l) for row in rows]

def bounds(row):
    return min(c.l for c in row),min(c.t for c in row),max(c.r for c in row),max(c.b for c in row)

def string(row,normalize=False):
    parts=[]
    for j,c in enumerate(row):
        if j and c.space and c.l-row[j-1].r>0.1:
            parts.append(' ')
        parts.append(c.s)
    text=''.join(parts)
    if normalize: text=lexical(text)
    return clean(text).strip()

def split_page(g,w,body,scaled=False):
    mid=w/2
    rows=buckets([c for c in g if c.size>=body*.89],1.6)
    # Infer a gutter from many baselines, not just the title or a wide caption.
    if scaled:
        # Mirrored print margins can move a narrow gutter left of page center.
        # Locate the empty strip just before repeated right-column starts.
        candidates=[]
        for row in rows:
            if len(row)<24:continue
            right=next((c for c in row if c.l>mid-2),None)
            if right and right.l<mid+body*3 and not any(right.l-body<c.l<right.l for c in row):
                candidates.append((round(right.l),right.y))
        if candidates:
            start,hits=Counter(x for x,_ in candidates).most_common(1)[0]
            if hits>=6:
                mid=start-body*.72
                first=min(y for x,y in candidates if abs(x-start)<2)
                cut=first-body*.65 if first>body*10 and any(
                    abs(c.l-mid)<5 and c.y<first-body for c in g) else 0
                return [(0,w,[c for c in g if c.y<cut]),
                        (0,mid,[c for c in g if c.y>=cut and c.l<mid]),
                        (mid,w,[c for c in g if c.y>=cut and c.l>=mid])]
    both=[r for r in rows if len(r)>25 and r[0].l<mid-45 and r[-1].r>mid+45]
    wide=lambda r:any(mid-5<c.l<mid+5 for c in r)
    # Require repeated right-column starts: sparse centered display math is not a gutter.
    starts=[next((c.l for c in r if c.l>mid),0) for r in rows if len(r)>24]
    right_hits=sum(.511*w<x<.562*w for x in starts)
    central=sum(mid<x<=.511*w for x in starts)
    if right_hits<6 or right_hits<=central*1.25 or (len(both)<3 and right_hits<12):
        return [(0,w,g)]
    # A full-width block may precede the two columns.
    first=min((r[0].y for r in both if not wide(r) and
               r[0].l<.26*w and len(re.findall('[A-Za-z]{3,}',string(r,True)))>=3),default=0)
    cross=[r[0].y for r in rows if wide(r) and len(r)>12 and r[0].y<first+3]
    cut=max(cross,default=0)+4
    # Some captions span the gutter even when the body baselines never line up.
    caption_rows=buckets([c for c in g if c.size>=body*.78],1.6)
    for i,row in enumerate(caption_rows):
        if not wide(row) or not re.match(r'^(?:Fig\.|Figure|Table)\s*\d+[.:]',string(row)):continue
        if row[0].y>w*.89:continue
        bottom=row[0].y
        for following in caption_rows[i+1:]:
            if following[0].y-bottom>body*1.7 or (not wide(following) and following[-1].r>mid+8):break
            bottom=following[0].y
        cut=max(cut,bottom+4)
    return [(0,w,[c for c in g if c.y<cut]),
            (0,mid,[c for c in g if c.y>=cut and c.l<mid]),
            (mid,w,[c for c in g if c.y>=cut and c.l>=mid])]

def group_y(c):
    # Tall paired glyphs can be encoded at their top edge, near the preceding line.
    if c.font=='txexs' and c.s in ('\x12','\x13','∫','∬','∭'):return (c.t+c.b)/2
    return c.y

def display_groups(chars,body,left,right):
    if not chars:return []
    main=buckets([c for c in chars if c.size>=.84*body],.15*body)
    seeds=[]
    barriers=[]
    tags=[]
    for line in main:
        y=median(c.y for c in line)
        s=string(line,True)
        compact=s.replace(' ','')
        words=[word for word in re.findall(r'[A-Za-z]{3,}',string(line))
               if word not in {'sin','cos','tan','log','exp','max','min','lim','cov','var'}]
        tag=re.search(r'\((\d{1,3})\)[.,]?$' ,compact)
        if tag and line[-1].r>right-125 and (len(words)<=2 or '=' in s): tags.append(y)
        equation=re.search('[=≔≈≡∝≤≥∼≃→]',s)
        prose=bool(re.search(CJK,s)) or len(words)>=4 and not (equation and line[0].l>left+0.28*(right-left) and len(words)<6) or (
            len(words)>=2 and not equation and not re.search('[∆∑∫√]',s))
        if tag and equation and len(line)>5 and line[-3].l-line[-4].r>body*1.8:
            prose=False
        if re.fullmatch(r'[01]\s*otherwise\.?',s):continue
        if re.search(r'\bif\b',s) and any(c.s in ('\x1a','(') and c.font=='txexs' and abs(y-c.y)<body*2.5 for c in chars):continue
        if re.match(r'^(?:and|or)\s+.{1,6}:$',s):
            barriers.append(y)
            continue
        if prose or (len(words) and not equation and len(s)>7 and '∫' not in s) or re.match(r'^(with|where|by|for)[.:,]?$',s,re.I):
            barriers.append(y)
            continue
        if not equation:continue
        if not tag and (len(compact)<5 or len(compact)>95) and not re.search('[∫∑]',s) and not (compact=='=' and left+(right-left)*.3<line[0].l<right-(right-left)*.3):continue
        if not tag and compact.count('=')>1 and all(len(p)<5 for p in compact.split('=')) and not re.search('[∫∑]',s):continue
        if not tag and line[0].l<left+.2*(right-left) and not re.search('[∫∑]',s) and (len(compact)<16 or words):
            barriers.append(y)
            continue
        if not tag and len(words)>=2 and line[0].l<left+body*2:continue
        if re.fullmatch(r'[\w]\s*=\s*[-−.\d]+',s):continue
        if len(re.findall(r'[A-Za-z]=[−\d]',compact))>=2 and not re.search('[∫∑]',s):continue
        if len(compact)<11 and len(words)>0 and line[0].l<left+75:continue
        seeds.append(y)
    # Group the numerator, denominator and scripts with their nearest equation baseline.
    # Multi-piece left braces enclose a single cases expression, not several displays.
    start=next((c for c in chars if c.s=='\uf8f1'),None)
    if start:
        end=next((c for c in chars if c.s=='\uf8f3' and abs(c.l-start.l)<3 and start.y<c.y<start.y+80),None)
        if end:
            enclosed=[y for y in seeds if start.y-3<y<end.y+3]
            if enclosed:
                primary=min(enclosed,key=lambda y:abs(y-(start.y+end.y)/2))
                seeds=[y for y in seeds if y==primary or y not in enclosed]
    groups=[]
    for i,y in enumerate(seeds):
        extra=next((t for t in tags if y+body<t<y+4.3*body and all(abs(t-z)>body*.6 for z in seeds)),None)
        prev=max([p for p in barriers if p<y]+[y-2.2*body])
        after=min([p for p in barriers if p>y]+[y+(5.6 if extra else 2.2)*body])
        lo=max(prev+body*.32,(y+seeds[i-1])/2 if i else 0)
        hi=min(after-body*.54,((extra or y)+seeds[i+1])/2 if i+1<len(seeds) else 1e4)
        # Keep the entire integral limit on the same side of a row boundary.
        if i and any(c.s=='∫' and seeds[i-1]-2*body<c.y<seeds[i-1] for c in chars):
            lo=max(lo,min(y-body, seeds[i-1]+body*1.24))
        if i+1<len(seeds) and any(c.s=='∫' and y-2*body<c.y<y for c in chars):
            hi=min(after-.54*body,max(hi,min(seeds[i+1]-body,y+body*1.24)))
        if after in barriers and any(c.s=='∂' or lexical(c.s)=='∂' for c in chars if after-.65*body<c.y<after):
            hi=min(hi,after-body*.9)
        # Do not let an orphan subscript from the preceding prose line join a display.
        items=[c for c in chars if lo<group_y(c)<=hi and not (prev in barriers and c.size<body*.7 and c.y<prev+.5*body)]
        if not items:continue
        label=''
        for line in buckets(items,1.2):
            if len(line)<3:continue
            tail=''.join(c.s for c in line)
            m=re.search(r'\((\d{1,3})\)$',tail)
            if m and line[-1].r>right-125 and (not m.start() or line[m.start()].l-line[m.start()-1].r>4):
                label=m[1]
                items=[c for c in items if c not in line[m.start():]]
                break
        if not items:continue
        if not label and re.search(r'\b(?:Theo|Exp|Num)\.|\bfBm\b',string(items)):
            continue
        box=bounds(items)
        if box[2]-box[0]<20 or box[3]-box[1]<.52*body:continue
        groups.append((lo,hi,items,label,y))
    return groups

def heading(s,row,body,cn):
    sz=median(c.size for c in row)
    if sz>=body*1.44 and len(s)>4:return '# '
    if cn:
        if re.match(r'^[一二三四五六七八九十]+、',s):return '## '
        if re.match(r'^[（(][一二三四五六七八九十]+[）)]',s):return '### '
    if re.match(r'^(Abstract|References|Acknowledg[e]?ments|Appendix)\b',s,re.I) and len(s)<35:return '## '
    if len(s)<85 and re.match(r'^\d{1,2}(?:\.\d+)*\.?\s*[A-Z]',s) and (sz>body*1.02 or any(re.search('Medi|Bold|Biolinum',c.font) for c in row)):
        return '### ' if re.match(r'^\d+\.\d',s) else '## '
    return ''

def lines(chars,body,cn):
    if not chars:return []
    major=buckets([c for c in chars if c.size>=body*.83],max(1.6,.29*body if cn else .14*body))
    minor=[c for c in chars if c.size<body*.83]
    loose=[]
    for c in minor:
        nearest=min(major,key=lambda r:abs(r[0].y-c.y),default=None)
        if nearest and abs(nearest[0].y-c.y)<body*.58:nearest.append(c)
        else:loose.append(c)
    rows=major+buckets(loose,2.5 if cn else 1.15)
    result=[]
    for row in rows:
        row.sort(key=lambda c:c.l)
        s=string(row)
        if not s:continue
        if cn:
            s=re.sub(r'(?<=[一-鿿]) +(?=[一-鿿])','',s)
        y=median(c.y for c in row)
        result.append((y,s,heading(s,row,body,cn),min(c.l for c in row)))
    return sorted(result)

def parse(data,illustrations=None):
    w,h=data['w'],data['h']
    chars=[Glyph(*v) for v in data['chars'] if v[0] and v[6]>0 and v[3]>=0 and v[1]<w]
    if not chars:return [],[],0
    body=Counter(round(c.size,1) for c in chars).most_common(1)[0][0]
    cn=sum(bool(re.search(CJK,c.s)) for c in chars)>len(chars)*.23
    g=[c for c in chars if .058*h<c.y<.948*h and c.l>.058*w]
    if any(re.search('Libertine',c.font) for c in g):
        g=[c for c in g if c.y>.081*h and c.y<.893*h]
    if not cn:
        g=[c for c in g if not ((c.y<.084*h or c.y>.93*h) and c.size<.93*body)]
    else:
        g=[c for c in g if c.y>.089*h or c.size>=body*1.25]
    blocks=[]
    formulas=[]
    for left,right,part in split_page(g,w,body,data.get('scaled',False)):
        if not part:continue
        if illustrations is not None and not cn:
            for row in buckets(part,1.5):
                cap=re.match(r'^(?:Fig\.|Figure)\s+(\d+)[.:]',string(row))
                if not cap or not (.2*h<row[0].y<.61*h):continue
                earlier=[c for c in part if c.y<row[0].y-2]
                if any(len(string(r))>(80 if right-left>w*.85 else 55) or string(r).startswith('Table ') or
                       (len(r)>23 and median(c.size for c in r)>body*1.25) for r in buckets(earlier,1.5)):break
                token=f'@@figure{len(illustrations)}@@'
                illustrations[token]=(cap[1],left,right,min(c.t for c in row))
                blocks.append(token)
                part=[c for c in part if c.y>=row[0].y-2]
                break
        groups=[] if cn else display_groups(part,body,left,right)
        text=[c for c in part if not any(lo<group_y(c)<=hi for lo,hi,*_ in groups)]
        events=lines(text,body,cn)
        for lo,hi,items,number,y in groups:
            idx=len(formulas)
            formulas.append(dict(box=[round(v,2) for v in bounds(items)],number=number,y=y,
                             glyphs=[list(c) for c in items]))
            events.append((y,f'@@eq{idx}@@','!',0))
        paragraph=''
        prev=0
        for y,s,prefix,x in sorted(events):
            if re.fullmatch(r'\d{1,3}',s) and (y<80 or y>h-95): continue
            caption=bool(re.match(r'^(Fig\.|Figure|Table)\s*\d+[.:]',s))
            if prefix or caption or y-prev>body*(1.84 if cn else 1.57) or (cn and re.match(r'^[①-⑨]',s)):
                if paragraph:blocks.append(paragraph)
                paragraph=''
            if prefix:
                if prefix=='### ' and (m:=re.match(r'^(\d+(?:\.\d+)+\s+.+?\.)\s+([A-Z].+)',s)):
                    blocks.append(prefix+m[1]); paragraph=m[2]
                elif prefix=='# ' and blocks and blocks[-1].startswith('# '): blocks[-1]+=' '+s
                else: blocks.append((prefix if prefix!='!' else '')+s)
            elif paragraph.endswith('\xad'):
                paragraph=paragraph[:-1]+s
            elif paragraph.endswith('-') and s[0].islower():
                paragraph=paragraph[:-1]+s
            else:
                paragraph+=(' ' if paragraph and not cn else '')+s
            prev=y
        if paragraph:blocks.append(paragraph)
    return blocks,formulas,body
