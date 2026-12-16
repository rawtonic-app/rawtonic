# Zeichnung in hellen Flächen nach dem Aufhellen

Die Zeichnung in der Lampe kommt teilweise zurück. Der Unterschied zwischen benachbarten Aufnahmen der Serie n00 liegt wieder im Budget. Ein Saum bei `f03` und ein kleiner Anstieg des Farbfehlers bleiben offen.

Mac mini mit Metal. Vergleich mit [Schritt 1](../hlfix1-2026-12-15/REPORT.md) auf `b1e939b7b`. Die Release-CLI `ea732b841d6b` enthält die Änderung bis `56ed15fb2`. Messungen bei +2 EV und Lichter −100, sofern nicht anders angegeben.

## Ergebnisse

| Messung in L* | vor Schritt 1 | Schritt 1 | Schritt 2 | Camera Raw |
| --- | ---: | ---: | ---: | ---: |
| Lampe, Kontrast der beiden Streifen | 0,80 | 0,80 | 8,43 | 15,25 |
| n00 mit +1 EV, p95 | 19,48 | 19,92 | 19,50 | |
| n00 mit +1 EV, Maximum | 22,40 | 22,90 | 22,42 | |
| Gemeldetes Foto +2,70 EV, 30 bis 60 | −12,07 | −0,72 | −0,72 | −3,42 |
| Dasselbe Foto, ab 80 | −35,07 | −8,45 | −8,46 | −9,01 |
| f03, Halo90 | 2,01 | 2,79 | 2,79 | 2,34 |

Die Lampe im 768-Pixel-Bild von `h2_bulb1266` wie in Schritt 1 gemessen, Mittel in Zeile 69 minus Zeile 78, Spalten 232 bis 252 ab null. Der Kontrast steigt gegenüber Schritt 1 um 7,63 L*. Bis zum Referenzwert fehlen 6,83 L*. Der Abstand der Streifen allein misst nicht ihre absolute Helligkeit.

Die Serienprüfung vergleicht mit `--decode-measures` identische Vorschaupixel. Bei n00 liegen p95 und Maximum 0,02 L* über dem Stand vor Schritt 1, unter dem erlaubten Zuwachs von 0,10 L*. Bei allen 300 Paaren gab es 130 bestehende Überschreitungen und keinen neuen Rückschritt.

Beim gemeldeten Foto vergleichen wir Lichter −100 mit Lichter 0 bei gleicher Belichtung. In den vier registrierten Helligkeitsbändern beträgt die Änderung im Export 0,00 / −0,72 / −7,15 / −8,46 L*. Camera Raw ergibt −1,73 / −3,42 / −5,99 / −9,01 L*. Alle drei Kontrollrezepte bleiben pixelgleich zum Stand vor Schritt 1.

## Fotovergleich

Der vollständige Lauf auf `val` mit 1.528 Exporten meldet keinen Fehler und 3 Warnungen. 78 Exporte ändern sich. Zwei Warnungen betreffen die Medianwerte von `h2_lx100` und `h2_r100`. Bei `c109` zeigt der Ausschnitt einen roten Fleck im hellen Schild (84 Pixel, +13,19 Lab lokaler Kontrast). Die Referenz ist dort ausgebrannt. Der Befund zählt als Warnung und bleibt offen. In den 13 Detailvergleichen gab es keinen Rückschritt. Der unabhängige Satz `chk` mit 610 Exporten meldet ebenfalls keinen Fehler. 34 Exporte ändern sich. Die drei Warnungen betreffen die Medianwerte auf `r4354`, `r7104` und `r970`. Auf allen vier Sätzen ändern sich nur die Kombinationen aus +2 EV und Lichter −100.

Auf 89 vollständigen Bildgruppen in `val` gibt es keine neuen Kontrastflecken über der Fehlergrenze. Der größte Zuwachs bei Halo90 beträgt 0,083 L* an der Lampe. `c043`, `c210`, `dz_19`, `hi02` und `c162` bleiben unverändert. Auf den registrierten Exporten in Referenzgröße geht kein zuvor freies Pixel ins Clipping. Bei 2.302 Pixeln sind wieder alle Kanäle unter der Schwelle, 50 wechseln von ganz weiß zu teilweise abgeschnitten. Auf `c038` erhöht das den Anteil teilweiser Überschreitungen gegenüber Camera Raw um zwei Pixel (0,00019 Prozentpunkte).

Im Entwicklungssatz `fresh` ändern sich elf von 272 Exporten. Kein Fehler. Die einzige Warnung betrifft schon vorher fehlende auswertbare Bereiche bei `f05/wbc`. Der Median der Reglerwirkung für `exph` bleibt bei rund 3,858 ΔE00. Die beiden Bilder `f01` und `f04` haben wieder die Medianfehler aus Schritt 1.

Im unabhängigen Satz `fresh-check` ändern sich sechs von 136 Exporten. Kein Fehler, eine Warnung für `f14/exph` mit +0,013 ΔE00 beim Median der Reglerwirkung. Über acht Bilder liegt der Median bei 3,9594 statt 3,9528 ΔE00. Der Anstieg von rund 0,0066 liegt unter 0,0100. Die frühere Variante lag mit +0,0106 um 0,0006 darüber.

Der Export `f03/exph` ist bytegleich zu Schritt 1. Über acht Fotos sinkt der Median des positiven Halo90-Überschusses von 0,208 auf 0,205 L*. Gegenüber 0,042 vor Schritt 1 liegt die Zunahme von rund 0,163 noch über 0,15. Der Saum bleibt in G02 offen.

Acht gezielte GPU-Tests auf Metal bestanden. Dazu gehören der Vergleich aller Tonwertversionen zwischen Anzeige und Export, die Vorschau mit begrenztem Speicher, Ausschnitte gegen Gesamtbild, helle Streifen, abgeschnittene Flächen und Kanten. Die Laufzeit der zwölf zusätzlichen Texturzugriffe auf hellen Flächen ist noch offen.

## Was die Zeichnung schützt

Die Schulter aus Schritt 1 greift an der Lampe gar nicht. Die Verschiebung der Helligkeitskurve liegt dort bei −0,69 EV. Es gibt keinen Dunkelzuschlag, den das Aufhellen zurücknehmen könnte. Bei n00 dagegen ändert schon eine schwache Rücknahme die ganze Kurve.

Ein lokaler heller Grundwert allein ergab in der Vorschau 15,13 L* Lampenkontrast, aber einen sichtbaren dunklen Rand an der Deckenleuchte von `c193`. Halo90 relativ zu Lichter 0 stieg von 1,45 auf 2,03. Eine Bedingung für die Größe der hellen Fläche ließ in einem Versuch sechs Kontrastflecken auf zwei Bildern übrig.

Der Kandidat liest je sechs gegenüberliegende Paare im ursprünglichen Bild, bis zum Radius des Strukturfilters. Nur eine von beiden Seiten heller eingefasste Stelle zählt. Die schwächere Seite begrenzt, wie viel Zeichnung aus dem lokalen Mittel der vierten Potenzen zurückkommen darf. Die vorhandene Kantengewichtung dämpft den Eingriff an starken Kanten. Der GPU-Test `highlights_keep_enclosed_detail_in_raised_whites` prüft eine einseitige Kante, einen Streifen und eine Kreuzung der gleichen Helligkeit.

Der verbleibende Saumbefund betrifft eine andere Wirkung. Die Paarprüfung kann dunklere Struktur innerhalb einer Lichtquelle schützen. Die großflächige Helligkeitsänderung aus Schritt 1 bleibt erhalten. Für eine weitere Untersuchung auf Entwicklungsbildern die Änderung des Grundtons getrennt vom lokalen Kantenprofil messen.

## Warum die Stärke in EV zählt

Der erste Versuch (`227a67efb`, CLI `53d32654481c`) blendete das erste Viertel des Gewichts weich ein. In einer gezielten Messung auf 89 vollständigen Quartetten aus `val` ergab das keine neuen Kontrastflecken über der Fehlergrenze und kein zusätzliches Clipping. Die größte Zunahme von Halo90 betrug 0,13 L*. Bei `fresh-check` gab es einen Fehler und zwei Warnungen. Die Prüfprotokolle enthalten auch diesen Versuch.

Im Entwicklungssatz `fresh` stieg die mediane Abweichung der Reglerwirkung für `exph` von 3,8582 auf 4,0405 ΔE00. Auf dunklen Bildern wie `f01` und `f04` kann schon ein kleines Gewicht die Mitteltöne stark verändern. Beim getrennten Vergleich kam die Abdunklung vom Einblenden des Gewichts. Deshalb dämpft die endgültige Fassung nur Verschiebungen unter 1/16 EV. Das Quadrat der Verschiebung sorgt für einen flachen Beginn. Die Paarprüfung blieb in diesem Versuch unverändert.

## Welche Strukturen als Zeichnung zählen

Bei der ersten Paarprüfung reichte ein einziges helles Paar. Im Prüfsatz gab es drei neue Kontrastflecken auf `r4354/exph` mit 437, 259 und 209 Pixeln. An der Kreuzung der Fenstersprossen und an der Lampe lagen einzelne Pixel bis zu 18,6 L* unter Schritt 1. Ein dunkler Export bei −3 EV zeigte eine andere Verteilung der Helligkeit. Die Änderung der Stärke in EV allein änderte an diesem Export kein Byte.

Bei einer Kantenkreuzung kann die Mitte entlang einer Richtung dunkler und in der anderen heller sein als die Umgebung. Im künstlichen GPU-Test fiel die Mitte der Kreuzung von 98,89 auf 90,01 L*. Die neue Prüfung verlangt ein zweites helles Paar und zieht das stärkste Gefälle von der schwächeren Steigung ab. Im Test bleibt die Kreuzung damit auf 0,01 L* beim Wert der Fläche. Der Streifen behält mehr als 2 L* Kontrast.

Die ungeschützte Variante hatte an der Lampe 13,77 L* Kontrast. Mit dem Abzug für alle Nachbarn blieben 5,97 L*, denn der dunkle Hintergrund außerhalb der Lampe zählte ebenfalls mit. Die endgültige Fassung wendet die gleiche Kantenprüfung auf Anstieg und Gefälle an. Damit bleiben 8,43 L*. Die Regel entstand am künstlichen Muster und am Entwicklungssatz. Es wurden keine Parameter an einen Kontrollsatz angepasst.

Bei der erneuten Kontrolle der drei betroffenen Ausschnitte (je 50 × 50 Pixel um die gemeldeten Stellen im Bild mit 1200 Pixeln langer Kante) sinkt die maximale lokale Abdunklung gegenüber Schritt 1 von 18,59 / 18,38 / 16,34 auf 0,70 / 1,29 / 1,79 L*.
