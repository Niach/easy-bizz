# Synthetic documents only. Every company, number and IBAN is made up.
# uv run --no-project --with reportlab --with pillow --with numpy --with pypdfium2 python make.py
import os
from reportlab.pdfgen import canvas
from reportlab.lib.pagesizes import A4
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
W,H=A4
out=os.path.dirname(os.path.abspath(__file__))
D=out+"/../../../desktop/assets/fonts/"
pdfmetrics.registerFont(TTFont("Inter",D+"Inter-Regular.ttf")); pdfmetrics.registerFont(TTFont("InterB",D+"Inter-SemiBold.ttf"))
def iban(bban,cc="DE"):
    n=int(bban+"".join(str(ord(c)-55) for c in cc)+"00"); return f"{cc}{98-n%97:02d}{bban}"
def grp(i): return " ".join(i[k:k+4] for k in range(0,len(i),4))
def ust(d8):
    p=10
    for c in d8:
        s=(int(c)+p)%10 or 10; p=(2*s)%11
    c=(11-p)%10; return "DE"+d8+str(c)
def page(name,ops,font=("Helvetica","Helvetica-Bold"),pages=None):
    c=canvas.Canvas(f"{out}/{name}.pdf",pagesize=A4)
    for p in (pages or [ops]):
        for o in p:
            if o[0]=="line": c.line(o[1],H-o[2],o[3],H-o[2]); continue
            x,y,s=o[:3]; size=o[3] if len(o)>3 else 9.5; al=o[4] if len(o)>4 else "l"; b=len(o)>5 and o[5]
            c.setFont(font[1] if b else font[0],size)
            (c.drawRightString if al=="r" else c.drawString)(x,H-y,s)
        c.showPage()
    c.save()
def foot(l,y=770): return [(56+i*130,y+11*j,s,7) for i,col in enumerate(l) for j,s in enumerate(col)]
me=[(56,150,"Laden am Markt"),(56,163,"Marktstraße 6"),(56,176,"23552 Lübeck")]
I1=iban("210500001234567890"); I2=iban("370400440532013000"); I3=iban("200411110123456789")
# 1 ordinary, 19 %
page("a_normal",[(56,70,"NORDPAPIER",22,"l",1),(56,130,"Nordpapier GmbH · Hafenweg 8 · 24103 Kiel",7)]+me+
[(400,150,"Rechnungsdatum:"),(540,150,"28.12.2026",9.5,"r"),(400,163,"Kundennummer:"),(540,163,"10842",9.5,"r"),(400,176,"Rechnungsnummer:"),(540,176,"R-2841",9.5,"r"),
(56,230,"Rechnung",16,"l",1),(56,260,"Pos."),(90,260,"Bezeichnung"),(400,260,"Menge",9.5,"r"),(470,260,"Einzelpreis",9.5,"r"),(540,260,"Gesamt",9.5,"r"),("line",56,265,540),
(56,280,"1"),(90,280,"Kartons Seidenpapier"),(400,280,"8",9.5,"r"),(470,280,"15,00 €",9.5,"r"),(540,280,"120,00 €",9.5,"r"),
(56,295,"2"),(90,295,"Geschenkband rot"),(400,295,"4",9.5,"r"),(470,295,"15,00 €",9.5,"r"),(540,295,"60,00 €",9.5,"r"),("line",56,305,540),
(380,325,"Nettobetrag"),(540,325,"180,00 €",9.5,"r"),(380,340,"zzgl. 19 % MwSt."),(540,340,"34,20 €",9.5,"r"),(380,357,"Gesamtbetrag",10,"l",1),(540,357,"214,20 €",10,"r",1),
(56,400,"Bitte überweisen Sie den Betrag bis zum 11.01.2027 unter Angabe der Rechnungsnummer."),(56,413,"Verwendungszweck: R-2841 / 10842")]
+foot([["Nordpapier GmbH","Hafenweg 8","24103 Kiel"],["Geschäftsführer: A. Muster","HRB 1234 Kiel","USt-IdNr.: "+ust("12345678")],["Musterbank Kiel","IBAN: "+grp(I1),"BIC: MUSTDE21XXX"]]))
# 2 mixed rates, table header row values below, Inter font
page("b_gemischt",[(540,70,"Kontor Kaffee KG",18,"r",1),(540,85,"Speicherstraße 4, 20457 Hamburg",8,"r")]+me+
[(56,240,"Rechnung Nr. RE-9814",14,"l",1),(56,262,"Belegdatum"),(160,262,"Lieferdatum"),(260,262,"Kunden-Nr."),(360,262,"Ihre USt-IdNr."),(56,275,"27.12.2026"),(160,275,"22.12.2026"),(260,275,"K-5512"),(360,275,ust("87654321")),
(56,310,"Artikel"),(330,310,"MwSt."),(540,310,"Betrag EUR",9.5,"r"),(56,325,"Espresso Hausmischung 12 kg"),(330,325,"7 %"),(540,325,"200,00",9.5,"r"),(56,340,"Filtertüten"),(330,340,"19 %"),(540,340,"79,00",9.5,"r"),
(330,380,"Summe netto"),(540,380,"279,00",9.5,"r"),(330,395,"MwSt. 7 % auf 200,00"),(540,395,"14,00",9.5,"r"),(330,410,"MwSt. 19 % auf 79,00"),(540,410,"15,01",9.5,"r"),(330,428,"Rechnungsbetrag EUR",10,"l",1),(540,428,"308,01",10,"r",1),
(56,470,"Zahlbar innerhalb 14 Tagen ohne Abzug.")]+foot([["Kontor Kaffee KG","Speicherstraße 4","20457 Hamburg"],["Steuernummer 41/123/45678","USt-ID "+ust("23456789")],["Hafenbank","IBAN "+I2]]),font=("Inter","InterB"))
# 3 credit note
page("c_gutschrift",[(56,70,"Glaswerk Alster e.K.",18,"l",1),(56,130,"Glaswerk Alster e.K. - Alsterufer 1 - 20354 Hamburg",7)]+me+
[(56,230,"Rechnungskorrektur / Gutschrift",14,"l",1),(56,255,"Gutschrift-Nr.: GS-184"),(56,268,"Datum: 23.12.2026"),(56,281,"zur Rechnung RE-7001 vom 01.12.2026"),(56,310,"Rücksendung 5 Vasen, Bruch"),(540,310,"-41,00 €",9.5,"r"),
(380,340,"Netto"),(540,340,"-41,00 €",9.5,"r"),(380,355,"USt 19%"),(540,355,"-7,79 €",9.5,"r"),(380,370,"Gutschriftsbetrag",9.5,"l",1),(540,370,"-48,79 €",9.5,"r",1),(56,410,"Der Betrag wird Ihrem Konto gutgeschrieben.")]+foot([["USt-IdNr. "+ust("34567891")],["IBAN "+grp(I3)]]))
# 4 with discount, paid by direct debit, several totals
page("d_skonto",[(56,70,"Büro Hansen",18,"l",1),(56,85,"Inh. Kim Hansen · Bahnhofstr. 12 · 23552 Lübeck",8)]+me+
[(350,150,"Rechnungs-Nr."),(450,150,"RE-88123"),(350,163,"Datum"),(450,163,"19. Dezember 2026"),(350,176,"Bestellung vom"),(450,176,"10.12.2026"),(350,189,"Lieferschein-Nr."),(450,189,"LS-4711"),(56,240,"RECHNUNG",16,"l",1),
(56,270,"Schreibtischstuhl"),(540,270,"222,10",9.5,"r"),(330,300,"Zwischensumme"),(540,300,"222,10",9.5,"r"),(330,315,"Umsatzsteuer 19,00 %"),(540,315,"42,20",9.5,"r"),(330,330,"Endsumme",9.5,"l",1),(540,330,"264,30",9.5,"r",1),(330,345,"abzgl. Anzahlung"),(540,345,"64,30",9.5,"r"),(330,360,"Noch zu zahlen",9.5,"l",1),(540,360,"200,00",9.5,"r",1),
(56,400,"Zahlbar bis 02.01.2027. Bei Zahlung innerhalb von 7 Tagen 2 % Skonto (195,71 €)."),(56,413,"Bitte geben Sie als Verwendungszweck RE-88123 an.")]+foot([["Steuer-Nr. 22/333/44444"],["Musterbank","IBAN "+grp(I1)]]))
# 5 small business
page("e_klein",[(56,70,"Malerbetrieb Muster",16,"l",1)]+me+[(56,220,"Rechnung R-2026-017 vom 23.11.2026",13,"l",1),(56,260,"Streichen Verkaufsraum"),(540,260,"2.150,00 €",9.5,"r"),(400,290,"Summe"),(540,290,"2.150,00 €",9.5,"r"),(56,330,"Gemäß § 19 UStG wird keine Umsatzsteuer berechnet."),(56,343,"Zahlungsziel: 14 Tage netto"),(56,700,"Malerbetrieb Muster, Inh. Toni Muster, Ring 3, 23552 Lübeck"),(56,711,"IBAN "+grp(I2))])
# 6 english supplier
page("f_english",[(56,70,"Acme Cloud Services Ltd",16,"l",1),(56,85,"1 Example Quay, Dublin 2, Ireland",8),(56,97,"VAT number IE1234567FA",8),(56,140,"Bill to: Laden am Markt, Marktstraße 6, 23552 Lübeck"),(56,200,"Invoice",18,"l",1),(56,225,"Invoice number"),(180,225,"INV-2026-00042"),(56,238,"Invoice date"),(180,238,"3 December 2026"),(56,251,"Due date"),(180,251,"2 January 2027"),(56,290,"Hosting December"),(540,290,"€1,250.00",9.5,"r"),(380,320,"Subtotal"),(540,320,"€1,250.00",9.5,"r"),(380,335,"VAT (0%, reverse charge)"),(540,335,"€0.00",9.5,"r"),(380,350,"Total",9.5,"l",1),(540,350,"€1,250.00",9.5,"r",1),(380,365,"Amount due",9.5,"l",1),(540,365,"€1,250.00",9.5,"r",1)])
# 7 two pages, total on the second
rows=[[(56,100+15*i,f"Artikel {i+1:03d}"),(540,100+15*i,"10,00 €",9.5,"r")] for i in range(40)]
page("g_zwei",None,pages=[[(56,50,"Glaswerk Alster e.K.",14,"l",1),(330,50,"Rechnung 2026/0931"),(330,63,"Datum 05.12.2026")]+sum(rows,[])+[(380,730,"Übertrag"),(540,730,"400,00 €",9.5,"r")],[(56,50,"Glaswerk Alster e.K.",14,"l",1),(330,50,"Rechnung 2026/0931"),(330,63,"Seite 2 von 2"),(380,100,"Übertrag"),(540,100,"400,00 €",9.5,"r"),(380,120,"Nettosumme"),(540,120,"400,00 €",9.5,"r"),(380,135,"19 % USt."),(540,135,"76,00 €",9.5,"r"),(380,150,"Bruttosumme",9.5,"l",1),(540,150,"476,00 €",9.5,"r",1),(56,190,"Der Betrag wird am 15.12.2026 per SEPA-Lastschrift eingezogen."),(56,760,"USt-IdNr. "+ust("34567891")+"  IBAN "+I3)]])
# not invoices
page("n_agb",None,pages=[[(56,70,"Allgemeine Geschäftsbedingungen",16,"l",1),(56,90,"der Nordpapier GmbH, Stand Januar 2026")]+[(56,120+14*i,f"§ {i//4+1} Die Rechnung ist innerhalb von 14 Tagen ohne Abzug zur Zahlung fällig, soweit nichts anderes gilt.") for i in range(44)]]*2)
page("n_lieferschein",[(56,70,"Kontor Kaffee KG",16,"l",1)]+me+[(56,230,"Lieferschein LS-10284",14,"l",1),(56,250,"Datum: 22.12.2026"),(56,280,"12"),(90,280,"Espresso Hausmischung 1 kg"),(56,295,"4"),(90,295,"Filtertüten"),(56,340,"Ware erhalten: ______________"),(56,360,"Die Rechnung erhalten Sie separat.")])
page("n_angebot",[(56,70,"Büro Hansen",16,"l",1)]+me+[(56,230,"Angebot Nr. A-412",14,"l",1),(56,250,"Datum: 12.12.2026"),(56,280,"Regal"),(540,280,"300,00 €",9.5,"r"),(380,300,"Netto"),(540,300,"300,00 €",9.5,"r"),(380,315,"MwSt. 19 %"),(540,315,"57,00 €",9.5,"r"),(380,330,"Gesamtbetrag"),(540,330,"357,00 €",9.5,"r"),(56,370,"Dieses Angebot gilt bis 31.01.2027.")])
page("n_werbung",[(56,100,"20 % auf alle Geschenkboxen!",26,"l",1),(56,140,"Nur bis 31.12.2026 im Onlineshop. Jetzt sparen!"),(56,160,"Gutscheincode: WINTER20"),(56,200,"Newsletter abbestellen")])
page("n_versand",[(56,100,"Ihre Bestellung ist unterwegs",20,"l",1),(56,130,"Versandbestätigung zu Bestellung 88120"),(56,145,"Sendungsnummer 00340434161094000000")])
page("n_datenschutz",[(56,100,"Datenschutzhinweise",20,"l",1)]+[(56,130+13*i,"Verantwortlich für die Verarbeitung Ihrer personenbezogenen Daten nach DSGVO ist die Musterfirma.") for i in range(30)])
page("n_preise",[(56,70,"Preisliste 2027",18,"l",1),(56,90,"Glaswerk Alster e.K., gültig ab 01.01.2027")]+sum([[(56,120+14*i,f"Vase Modell {i}"),(540,120+14*i,f"{12+i},90 €",9.5,"r")] for i in range(30)],[]))
page("n_mahnung",[(56,70,"Nordpapier GmbH",16,"l",1)]+me+[(56,230,"1. Mahnung",14,"l",1),(56,250,"Datum: 20.12.2026"),(56,280,"Rechnung R-2700 vom 01.11.2026"),(540,280,"99,00 €",9.5,"r"),(56,300,"Offener Betrag"),(540,300,"99,00 €",9.5,"r")])
page("n_auftrag",[(56,70,"Nordpapier GmbH",16,"l",1)]+me+[(56,230,"Auftragsbestätigung AB-551",14,"l",1),(56,250,"Datum: 20.12.2026"),(380,300,"Gesamtbetrag"),(540,300,"99,00 €",9.5,"r")])

import io
import pypdfium2 as pdfium
from PIL import Image,ImageFilter,ImageOps
from reportlab.pdfgen import canvas
from reportlab.lib.utils import ImageReader
import numpy as np
o=out
def scan(src,dst,dpi=200,rot=0,blur=0,noise=0,q=70,lo=0,hi=255,down=1):
    d=pdfium.PdfDocument(f"{o}/{src}.pdf"); c=None
    for i in range(len(d)):
        im=d[i].render(scale=dpi/72).to_pil().convert("L")
        if down!=1: im=im.resize((int(im.width/down),int(im.height/down)),3)
        if rot%90: im=im.rotate(rot,resample=3,expand=False,fillcolor=240)
        elif rot: im=im.rotate(rot,expand=True)
        if blur: im=im.filter(ImageFilter.GaussianBlur(blur))
        a=np.asarray(im,float); a=lo+a*(hi-lo)/255
        if noise: a+=np.random.default_rng(1).normal(0,noise,a.shape)
        im=Image.fromarray(a.clip(0,255).astype("uint8"))
        b=io.BytesIO(); im.save(b,"JPEG",quality=q); b.seek(0)
        w,h=(595.3,841.9) if im.height>im.width else (841.9,595.3)
        if c is None: c=canvas.Canvas(f"{o}/{dst}.pdf")
        c.setPageSize((w,h)); c.drawImage(ImageReader(b),0,0,w,h); c.showPage()
    c.save()
scan("a_normal","s_a_gut",150,q=50)
scan("b_gemischt","s_b_schief",150,rot=2.3,noise=6,lo=40,hi=235,q=45)
scan("d_skonto","s_d_90",150,rot=90,noise=4,q=45)
scan("a_normal","s_a_180",150,rot=180,q=50)
scan("c_gutschrift","s_c_100dpi",100,blur=.4,noise=8,q=40)
scan("a_normal","s_a_unlesbar",60,blur=1.3,noise=15,q=20,lo=120,hi=220)
scan("g_zwei","s_g_zwei",150,rot=-1.2)
scan("n_lieferschein","s_n_liefer",150,rot=1)
