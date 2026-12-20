"""Offline PDFium glyph extraction. Page coordinates are in points from the top left."""
import ctypes as ct
import math
import pypdfium2 as pdf
import pypdfium2.raw as raw

def extract(page):
    w,h = page.get_size()
    text = page.get_textpage()
    chars=[]
    matrix=raw.FS_MATRIX()
    scaled=0
    space=False
    ox,oy=ct.c_double(),ct.c_double()
    font=ct.create_string_buffer(180)
    for i in range(text.count_chars()):
        ch=chr(raw.FPDFText_GetUnicode(text,i))
        if 0xD800 <= ord(ch) < 0xDC00:
            tail=raw.FPDFText_GetUnicode(text,i+1) if i+1<text.count_chars() else 0
            ch=chr(0x10000+(ord(ch)-0xD800)*1024+tail-0xDC00) if 0xDC00<=tail<0xE000 else '�'
        elif 0xDC00 <= ord(ch) < 0xE000:
            continue
        if ch in '\r\n\t ':
            space=True
            continue
        if raw.FPDFText_IsGenerated(text,i):continue
        l,b,r,t=text.get_charbox(i)
        if not raw.FPDFText_GetCharOrigin(text,i,ox,oy):continue
        raw.FPDFText_GetFontInfo(text,i,font,180,None)
        face=font.value.decode(errors='replace').split('+')[-1]
        size=raw.FPDFText_GetFontSize(text,i)
        # Some publishers put all font sizes into the text matrix (Tf=1).
        if size == 1 and raw.FPDFText_GetMatrix(text,i,matrix):
            height=math.hypot(matrix.c, matrix.d)
            if height>3:
                size=height
                scaled+=1
        chars.append([ch,*[round(v,2) for v in (l,h-t,r,h-b,h-oy.value,size)],face,space])
        space=False
    bars=[]
    for obj in page.get_objects(filter=[raw.FPDF_PAGEOBJ_PATH],max_depth=1):
        l,b,r,t=obj.get_bounds()
        if t-b<1.35 and 2.6<r-l<w*.72:
            bars.append([round(l,2),round(r,2),round(h-(t+b)/2,2)])
    text.close()
    return dict(w=w,h=h,chars=chars,bars=bars,scaled=scaled>len(chars)/2)
