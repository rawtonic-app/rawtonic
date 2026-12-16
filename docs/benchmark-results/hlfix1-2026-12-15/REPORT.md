# HLFIX1 · Lichter −100 bei positiver Belichtung

## Runde 3 nach der Farbkorrektur am 16.12.2026

Das Ausgangsbild bestimmte auch nach dem Aufhellen noch, wie stark Lichter gedrückt wurden. Damit traf der Zuschlag für dunkle Aufnahmen nach +2,70 EV große Teile des Motivs. Die Korrektur nimmt den Zuschlag mit steigendem belichtetem Median zurück. Sie trennt lokale Zeichnung in den Lichtern vor der weichen Schulter ab. Die getrennte Vorschau berechnet die Stärke in beiden Stufen aus denselben Reglern wie der Export.

Die erste Fassung rollte auch gesättigte Kanäle ohne zurückgenommenen Zuschlag ab. Der GPU-Test fand zwei Farbfehler und 20 Säume an einer blauen Fläche. Beide Schultern sind jetzt an die tatsächliche Rücknahme gekoppelt. Die erste setzt am Lichtereinsatz weich ein. Die gezielte Prüfung bei +1 und +2 EV besteht mit 9.499 Fällen. Sieben GPU-Tests und der Test zur Aufteilung des Shaders bestehen ebenfalls. Keine Testgrenze wurde geändert. Die Kontrollsätze dienten nur zur Prüfung.

### Änderung von L* gegenüber Lichter 0 bei gleicher Belichtung

Gemeldetes RAW, +2,70 EV, Lichter −100. Die vier Bänder richten sich nach dem Ergebnis von Camera Raw. Für den Export wurden die registrierten 16-Bit-Bilder auf 1.536 Pixel verkleinert. Weißabgleich 2950/+10 in Rawtonic, wie aufgenommen in Camera Raw 19.0.

| Export | unter 30 | 30 bis 60 | 60 bis 80 | ab 80 |
| --- | ---: | ---: | ---: | ---: |
| main | −0,22 | −12,07 | −30,53 | −35,07 |
| Korrektur | 0,00 | −0,72 | −7,15 | −8,45 |
| Camera Raw | −1,73 | −3,42 | −5,99 | −9,01 |

Tischtuch −29,56 → −6,86 L* bei −4,12 in Camera Raw. Holz −35,87 → −9,83 bei −9,09. Die drei Kontrollbilder einschließlich Lichter −100 bei 0 EV sind pixelgleich mit main. Für die kleinere Vorschau sind es in den Mitteltönen −0,34 und in den Lichtern −9,18 L* bei −3,44 und −9,00 in Camera Raw.

### Foto-Gate auf dem Mac mini mit Metal

Release-CLI `f7e1cf241a66` gegen `357eeb4024`. Nur 14 von 2.546 Exporten ändern sich. Alle 14 verwenden +2 EV und Lichter −100. Die 13 Detailprüfungen zeigen keinen Rückschritt. Die Serie vergleicht 300 Paare mit dem neuen Stand aus `47a3ea38e`. Dabei bleiben 130 Grenzwertüberschreitungen und kein weiterer Rückschritt.

| Satz | Exporte | geändert | Fehler | Warnungen |
| --- | ---: | ---: | ---: | ---: |
| val | 1.528 | 3 | 0 | 1 |
| chk | 610 | 4 | 0 | 1 |
| fresh | 272 | 5 | 0 | 4 |
| fresh-check | 136 | 2 | 2 | 0 |

Bei den 89 Fotos mit allen vier Einstellungen bleiben die Mediane der Bildmittel auf zwei Stellen gleich. Das betrifft die ganze Reihe, einzelne dunkle Aufnahmen ändern sich deutlich. Die Lichter werden im Median nach wie vor stärker abgedunkelt als in Camera Raw. Gemessen wie in Runde 1.

| Export | unter 30 | 30 bis 60 | 60 bis 80 | ab 80 |
| --- | ---: | ---: | ---: | ---: |
| Rawtonic +2 EV | −0,01 | −1,12 | −7,77 | −10,49 |
| Camera Raw +2 EV | −0,59 | −1,49 | −2,55 | −2,63 |
| Rawtonic 0 EV | 0,00 | −1,28 | −7,76 | −9,22 |
| Camera Raw 0 EV | −0,98 | −5,23 | −10,59 | −7,25 |

Bei den 89 vollständigen Quartetten aus `val` mit +2 EV und Lichter −100 gibt es im Export keine neuen Kontrastflecken über der Fehlergrenze und weder in der Vorschau noch im Export mehr Clipping als bisher, auch getrennt nach neutral und teilweise. 88 Fotos halten die strengere Saumgrenze von +0,50 L* ein. Bei `c162` steigt Halo90 von 3,86 auf 5,06 L*, Camera Raw liegt bei 5,06. Bei `c043`, `c210` und `hi02` bleibt der Wert gleich, bei `dz_19` wächst er um 0,31 L*.

**Offen in G02.** Im getrennten Satz `fresh-check` treten zwei echte Fehler gegenüber der bisherigen Referenz auf. Bei `f03/exph` steigt Halo90 von 2,01 auf 2,79 L* gegenüber 2,34 in Camera Raw. Der Median des positiven Überschusses über Camera Raw steigt von 0,04 auf 0,21 L* um 0,17 bei erlaubten 0,15. Schon vor der Farbkorrektur lagen beide Werte über dem Budget. Die Ausgabe `BLESSED` protokolliert den neuen Vergleichsstand auch bei Fehlern.

Der Kontrast der Lampenstreifen beträgt wieder 0,80 L* wie auf main, nach 0,63 im ersten Versuch. Camera Raw erreicht 15,25 L*. Für die Serie `n00/exph/+1` weiter gegen die Ausgangswerte von `c502d1dd5` prüfen. p95 steigt von 19,48 auf 19,92 und das Maximum von 22,40 auf 22,90 L*. Mit dem erlaubten Zuwachs von 0,10 liegen die Grenzen für den nächsten Schritt bei 19,58 und 22,50 L*.

## Frühere Runde 3 vor der Farbkorrektur

**Gestoppt vor dem Bless.** Bei `c162` wächst Halo90 um 1,19 L*. Der Auftrag lässt pro Foto höchstens 0,50 L* über main zu, unabhängig vom Vergleich mit Camera Raw. Das reguläre Gate verlangt zusätzlich mehr als 0,25 L* Abstand über Camera Raw. Deshalb meldet `scripts/photo-gate.sh --photos c162` bei 17 Einstellungen nur PARTIAL mit null Fehlern. Nur `exph` hat sich dort geändert.

| Halo90 in L* bei +2 EV und Lichter −100 | main | Runde 3 | Änderung | Camera Raw |
| --- | ---: | ---: | ---: | ---: |
| c043 | 6,09 | 6,09 | 0,00 | 6,31 |
| c210 | 7,33 | 7,38 | +0,05 | 7,52 |
| dz_19 | 7,99 | 8,30 | +0,31 | 6,29 |
| hi02 | 7,48 | 7,48 | 0,00 | 5,75 |
| c162 | 3,86 | 5,05 | +1,19 | 5,06 |

Die Aufhellung bei `c162` betrifft auch große Flächen. Auf 96,79 % der gültigen Pixel steigt L* gegenüber main um mehr als 1. Der mittlere absolute Abstand zu Camera Raw fällt von 19,68 auf 11,80 L*. Der Saumwert allein sagt bei dieser Reglerkombination wenig darüber aus, ob die Korrektur über die Kante greift.

Mac mini, Metal, Release-CLI `51e5211c3028`. Für die 89 vollständigen `val`-Quartette nur `exph` neu exportiert und wie im Gate gegen die vorhandenen Grundbilder und Registrierungen von `357eeb4024` gemessen. 88 von 89 halten das strengere Saumbudget ein. Null neue Kontrastflecken über der Fehlergrenze von Schritt 1. Kein Zuwachs beim zusätzlichen Clipping gegenüber CR, auch getrennt nach neutral und teilweise, im Export und in der Vorschau aus Runde 2. Kein vollständiger Gate-Lauf.

* Gemeldetes Bild bei +2,70 EV, gleiche Reihenfolge der vier Bänder wie unten. In der Vorschau −0,01 / −0,34 / −5,39 / −9,18 L*, im Export 0,00 / −0,72 / −7,15 / −8,45 L*. Alle drei Exportkontrollen bleiben pixelgleich mit main.
* Lampenstreifen wie in Runde 2. 0,63 L* nach 0,07 mit der Schulter allein, unter main mit 0,80 und CR mit 15,25 L*. Die Schulter lässt noch zu wenig Zeichnung durch.
* 50 Serienpaare für `exph`. Bei `n00` und +1 EV wächst p95 von 19,48 auf 19,92 L*, das Maximum von 22,40 auf 22,90. Beide überschreiten die erlaubte Zunahme von 0,10 L*.

Die Korrektur nimmt den Zuschlag für dunkle Aufnahmen zurück, wenn der Median nach Belichtung in den Bereich von 9 bis 18 % linearer Helligkeit steigt. Vor der Schulter trennt sie dunklere Details über Weiß vom lokalen Grundwert. Dafür gewichtet sie die zwölf vorhandenen Nachbarn nach Abstand in EV und blendet sie zwischen 1,5 und 2,5 EV aus. Beide Teile der geteilten Vorschau müssen die Stärke aus den aufsummierten Reglern vor der ersten Trennstelle ableiten. Eine lokale Variable der Tonstufe ist hinter `SPLIT_CUT2` nicht mehr sichtbar.

## Schritt 1 · Export mit 63gs

**Vor dem Bless gestoppt.** Die weiche Schulter hält die Mitteltöne im gemeldeten Bild hell, verstärkt aber auf anderen Fotos die Säume an Kanten. Die Lücke bei der Lampenzeichnung bleibt offen (G02).

Die Stärke nutzt den Zuschlag aus der Aufnahme und die wirksame Belichtung E des Pixels. Bis +2 EV läuft die Obergrenze für den Zuschlag in einem dunklen Bild mit smoothstep aus. Ab +2 EV gilt die Begrenzung aus Runde 1. Beide Schultern von 63gs erreichen bei +2 EV und Lichter −100 ihre volle Stärke. Der Regler Weiß bleibt unverändert.

Änderung in L* bei +2,70 EV gegenüber Lichter 0. Volle 16-Bit-Exporte wie in Runde 1, auf 1536 Pixel verkleinert, Bänder nach dem Ergebnis von Camera Raw. Die drei Kontrollen (Lichter 0 bei beiden Belichtungen sowie Lichter −100 bei 0 EV) sind pixelgleich mit main.

| Fassung | unter 30 | 30 bis unter 60 | 60 bis unter 80 | ab 80 |
| --- | ---: | ---: | ---: | ---: |
| main | −0,22 | −12,07 | −30,53 | −35,07 |
| Shader | 0,00 | −0,72 | −7,15 | −8,45 |
| Camera Raw | −1,73 | −3,42 | −5,99 | −9,01 |

Auf der Tischdecke sinkt der Verlust von 29,56 auf 6,86 L* (CR 4,12), auf dem Holz von 35,87 auf 9,83 L* (CR 9,09).

### Kanten im Foto-Gate

Für die Freigabe zählt Halo90 von `exph` gegenüber dem Grundbild. Die Vorschau in Runde 2 misst dagegen nur die Wirkung des Lichterreglers bei bereits erhöhter Belichtung. Sie kann Saumfehler im Export übersehen. Das Gate vergleicht die Helligkeitsänderung 4 bis 8 und 16 bis 24 Pixel neben Kanten. Ein Anstieg um mehr als 0,50 L* gegenüber main bei zugleich mehr als 0,25 L* über Camera Raw überschreitet das Budget.

| Foto | main | Shader | Zuwachs | Camera Raw |
| --- | ---: | ---: | ---: | ---: |
| c043 | 6,09 | 7,72 | +1,63 | 6,31 |
| c210 | 7,33 | 8,55 | +1,22 | 7,52 |
| dz_19 | 7,99 | 8,67 | +0,68 | 6,29 |
| h2_office208 | 3,71 | 4,01 | +0,30 | 3,48 |
| hi02 | 7,48 | 8,70 | +1,21 | 5,75 |

Mac mini M4 Pro, Metal, Release-CLI `a005dd54bfc3`, Vergleich mit den lokalen Renderings von `357eeb4024`. Zuwachs vor Rundung berechnet. Gezielte Gegenprobe mit `scripts/photo-gate.sh --photos c210,c043,hi02,dz_19,h2_office208`. Nur die fünf `exph` unter 85 Exporten ändern sich. Kein zusätzliches neutrales oder teilweises Clipping gegenüber Camera Raw in diesen fünf Fällen. 52 Fehler, davon vier einzelne Säume, der Median des Saumüberschusses (+1,18 bei erlaubten +0,15 L*) und 47 Kontrastflecken (44 auf hi02, zwei auf dz_19, einer auf c043). Das ist eine gezielte Auswahl auffälliger Bilder, kein vollständiger Durchlauf.

## Runde 2 · Weiche Schulter

**Kein neues Clipping, aber zu wenig Zeichnung in sehr hellen Flächen.** Die Messversion auf Metal wiederholt die 53 Fälle aus Runde 1. Die Schulter in der linearen Lichterkorrektur allein lässt mindestens zwei Fälle übrig. Mit einer zweiten Schulter nach der Grundfarbe steigt bei keinem der 89 Fotos das Clipping gegenüber `main`, auch ohne Toleranz. Alle 28 Schultervarianten verschlechtern jedoch mindestens einen Kantensaum in der Vorschau. Kein Produktbau, vollständiges Foto-Gate oder Bless.

Änderung in L* gegenüber Lichter 0 bei gleicher Belichtung, diesmal nur im 768-Pixel-Pfad von `--decode-measures`. Bänder wie in Runde 1. Der Versuch `63gs` hat unter den Varianten ohne neues Clipping und ohne Rückschritt in der Serie den kleinsten Median des mittleren absoluten Fehlers der Helligkeitsänderung (1,42 statt 5,45 L* auf `main`).

| Bild und Belichtung | Variante | unter 30 | 30 bis unter 60 | 60 bis unter 80 | ab 80 |
| --- | --- | ---: | ---: | ---: | ---: |
| Meldung +2,70 | main | −0,13 | −6,28 | −25,54 | −35,84 |
| Meldung +2,70 | 63gs | −0,01 | −0,34 | −5,39 | −9,18 |
| Meldung +2,70 | CR | −1,74 | −3,44 | −5,98 | −9,00 |
| 89 Fotos +2 | 63gs | +0,01 | −0,28 | −1,80 | −2,62 |
| 89 Fotos +2 | CR | −0,63 | −1,48 | −2,51 | −2,69 |

Bei `h2_bulb1266` zeigt eine Kontrollbelichtung mit −4 EV die Fassung deutlich. Zwei Streifen der Lampe unterscheiden sich dort um 25,45 L*, in CR bei +2 mit Lichter −100 um 15,25, auf `main` um 0,80 und bei `63gs` um 0,07. Beste Schulter nur 0,54. Gemessen in den Zeilen 69 und 78, Spalten 232 bis 252 ab null, jeweils im eigenen 768-Pixel-Bild. Die Kurven nähern sich Weiß so flach, dass auch unterschiedliche Eingangswerte fast gleich aussehen.

Mit zusätzlicher kantengedämpfter Detailverstärkung im Ausgabebild erreicht die Lampe höchstens 27,4 % des hellen CR-Gradienten. Nächster Ansatz für diese Lücke ist, den lokalen Helligkeitsunterschied schon **vor** der Schulter in Szenen-EV zu sichern. Gegenproben sind die Fassung, die Säume auf c210 und die hellen Flecken auf hi02.

### Messung zu [round2.tsv](round2.tsv)

Temporäre Mess-CLI mit Rendercode von `c502d1dd5`. Wie Runde 1, registriert über die aufgehellten Bilder ohne Lichterzug. `p` multipliziert die drei Perzentile mit 2 hoch E, `s` nutzt die Begrenzung aus Runde 1. Über dem Knie k wird der Überstand d zu d/(1+d/h) oder d/√(1+(d/h)²), h ist Grenzwert minus k. Beide Funktionen steigen stetig mit Steigung 1 am Knie. 50 ist die Kontrolle. Sonst bedeutet die Zehnerstelle 5 oder 6 den Grenzwert 1 oder 1,5. Endziffern 1/2 nutzen die erste, 3/4 die zweite Formel je Kanal, 5 die zweite nach dem größten Kanal mit gemeinsamem Faktor. Knie 0,5 bei ungerader, 0,75 bei gerader Endziffer. `g` ergänzt hinter der Grundfarbe die zweite Formel je Kanal ab 0,93 mit Grenzwert 1.

Clipping wie in Runde 1. Halo90 hier relativ zu Lichter 0 bei +2, mit den Grenzwerten aus `logic.halo_worse`. Die Serie umfasst die 50 `exph`-Paare aus `series.py`, bei `63gs` bleiben sechs bestehende Grenzwertüberschreitungen. Detailprobe separat auf 51gs, 53gs und 63gs mit 1/12 EV Abzug bis L* 55, auslaufend bis 80, bilateralem Mittel (15 L*, etwa 16 px), Differenz D, Verstärkung D·exp(−(D/15)²) aus der Variante oder aus main mit Faktoren 0,25 bis 3, eingeblendet von L* 60 bis 90 und begrenzt durch die verbleibende Helligkeitsreserve.

## Runde 1 · Stärke der Lichterkorrektur

**Die getestete Korrektur verfehlt das Ziel.** Im gemeldeten Bild bleiben die Mitteltöne hell. In 53 von 89 anderen Fotos brennen aber mehr Stellen aus als erlaubt. Kein Shader-Bau, kein vollständiges Foto-Gate, kein Bless.

In `shader.wgsl` liest `apply_highlights_adjustment_v14` die um +2,70 EV aufgehellten Bildpunkte (Faktor 6,50). `hl_v3_shift` bestimmt Stärke und Schwelle aus der Helligkeit vor dem Regler. Der Zuschlag bleibt bei +0,50 EV statt −0,78 EV mit angepassten Perzentilen. Die lokale Korrektur erfasst so auch große mittelhelle Flächen. 79 % des Bildes verlieren mehr als 2 L*.

## Änderung gegenüber Lichter 0 in L*

Bänder nach dem Ergebnis von Camera Raw mit Lichter −100. Je Bild der Mittelwert auf deckungsgleichen Stellen, für die Testreihe der Median der Bildmittel. RT steht für Rawtonic, CR für Camera Raw.

| Bild und Belichtung | Programm | unter 30 | 30 bis unter 60 | 60 bis unter 80 | ab 80 |
| --- | --- | ---: | ---: | ---: | ---: |
| Meldung +2,70 | RT | −0,22 | −12,07 | −30,53 | −35,07 |
| Meldung +2,70 | CR | −1,73 | −3,42 | −5,99 | −9,01 |
| Meldung 0 | RT | −0,41 | −17,53 | −36,21 | zu klein |
| Meldung 0 | CR | −3,27 | −21,41 | −18,20 | zu klein |
| 89 Fotos +2 | RT | −0,01 | −1,12 | −7,77 | −10,49 |
| 89 Fotos +2 | CR | −0,59 | −1,49 | −2,55 | −2,63 |
| 89 Fotos 0 | RT | 0,00 | −1,28 | −7,76 | −9,22 |
| 89 Fotos 0 | CR | −0,98 | −5,23 | −10,59 | −7,25 |

Auf der Tischdecke fallen bei +2,70 EV 29,56 statt 4,12 L* weg, auf dem Holz 35,87 statt 9,09. Bei 0 EV zieht CR die Mitteltöne selbst stark herunter. Ein fester Schutz bis L* 60 bei jeder Belichtung würde das verfehlen.

## Obergrenze für eine Änderung der Stärke

Die CLI tauscht mit `--decode-measures` nur die drei Helligkeitswerte auf festen Bildpunkten. Die 768-Pixel-Vorschau hat eine andere Grundhelligkeit als der Export.

* Anheben aller drei Werte um die Belichtung verschlechtert 24 Serienwerte für `exph`. Ein Beschnitt verschiebt `car2/left` um bis zu 4,13 L*.
* Zuschlag s bei positiver Belichtung E auf `clamp(min(s − E/2, −E/4), −2, 0)` begrenzen. In der Vorschau des Beispiels sinken Mitteltöne um 0,34 statt 6,28 L*, Lichter um 9,15 statt 35,84. Keine Verschlechterung bei 50 Serienpaaren, sechs Grenzwerte weiter überschritten. 70 von 86 Fotos treffen beide Tonziele, mit Clipping nur 26. Bei `ph40` steigt zusätzliches Clipping von 0,76 auf 27,56 %.
* Freie Wahl je Foto unter neun Zuschlägen von 0 bis −2 EV in Viertelstufen erreicht nur 45 von 86 mit allen drei Zielen. Eine weiche Schulter ab 0,93 je Ausgabekanal kann abgeschnittene Details nicht zurückholen. Bei `ffv_a200` fällt `hi_detail` gegenüber CR dabei von 0,83 auf 0,67.

Als Nächstes den hellsten Kanal vor dem Verlust der Zeichnung weich begrenzen. Zuerst Clipping und Details an `ph40` und `ffv_a200` prüfen, dann die Serien.

## Messgrundlage

Mac mini, Metal, `c502d1dd5`. Gate-CLI `357eeb402` mit gleichem Rendercode. 16 verkleinerte Neu-Exporte von c000, c007, c016 und c287 pixelgleich zum gespeicherten Satz. Meldung mit Weißabgleich 2950/+10, CR 19.0 wie aufgenommen, 16 Bit sRGB auf 1536 Pixel verkleinert. Für `val` alle vollständigen Quartette, Registrierung über `def`, Raster 5 × 5. Bei 0 EV die CR-Basis zu `hl-100`. Bei +2 stammen `exp+2` und `exph` aus CR 19.0 und 18.7. Deren Grundbilder weichen im Mittel höchstens 0,05 L* je Foto ab.

Vorschau über die +2-Grundbilder registriert. Bei drei Fotos fehlen mindestens 32 Punkte oder 0,1 % Fläche je benötigtem Band. Annahme für positive Belichtung jeweils höchstens 2 L* mittlere absolute Änderung bei 30 bis unter 60 und Abstand zum mittleren CR-Abzug ab 80. Alle 89 Fotos auf zusätzliches Clipping gegenüber CR geprüft, höchstens 0,5 Prozentpunkte Zuwachs gegenüber bisher, insgesamt und getrennt nach neutral und teilweise.
