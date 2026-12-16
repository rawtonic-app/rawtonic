# Zeichnung in hellen Flächen nach dem Aufhellen

**Schritt 2 bleibt auf dem Zweig.** Die Lampenfassung wird deutlich und die Serie bleibt im Budget. Der Saumwert von `f03` bleibt jedoch unverändert und der unabhängige Fotosatz meldet einen neuen Fehler. Kein Bless für diesen Schritt.

Mac mini, Metal, Stand nach [Schritt 1](../hlfix1-2026-12-15/REPORT.md) mit `b1e939b7b`. Der Kandidat `227a67efb` hat die Release-CLI `53d32654481c`. Die Kontrollen beziehen sich auf +2 EV und Lichter −100, falls keine andere Belichtung angegeben ist.

## Ergebnisse

| Messung in L* | vor Schritt 1 | Schritt 1 | Schritt 2 | Camera Raw |
| --- | ---: | ---: | ---: | ---: |
| Lampe, Kontrast der beiden Streifen | 0,80 | 0,80 | 13,77 | 15,25 |
| n00 mit +1 EV, p95 | 19,48 | 19,92 | 19,49 | |
| n00 mit +1 EV, Maximum | 22,40 | 22,90 | 22,41 | |
| Gemeldetes Foto +2,70 EV, 30 bis 60 | −12,07 | −0,72 | −0,72 | −3,42 |
| Dasselbe Foto, ab 80 | −35,07 | −8,45 | −8,46 | −9,01 |
| f03, Halo90 | 2,01 | 2,79 | 2,79 | 2,34 |

Die Lampe im 768-Pixel-Bild von `h2_bulb1266` wie in Schritt 1 gemessen, Mittel in Zeile 69 minus Zeile 78, Spalten 232 bis 252 ab null. Der helle Streifen bleibt mit 99,94 heller als in Camera Raw mit 95,19. Der dunkle fällt auf 86,17 gegenüber 79,94. Der Kontrast allein sagt daher nicht, dass die Helligkeit stimmt.

Die Serie wurde mit `--decode-measures` auf identischen Vorschaupixeln gegen `c502d1dd5` gemessen. Bei den 50 Paaren für `exph` kein neuer Rückschritt über 0,10. 42 bestehende Überschreitungen bleiben. Für das gemeldete Foto ergaben die vier registrierten Exportbänder 0,00 / −0,72 / −7,15 / −8,46. Die drei Kontrollrezepte blieben pixelgleich zum Ausgangsstand.

Für 89 vollständige Quartette in `val` wurden nur die `exph`-Bilder neu exportiert und mit den Grundbildern und Registrierungen von Schritt 1 gemessen. Keine neuen Kontrastflecken über der Fehlergrenze, kein Zuwachs beim zusätzlichen Clipping gegenüber Camera Raw, auch getrennt nach neutral und teilweise. Größter Anstieg von Halo90 um 0,13 an der Lampe. `dz_19` sinkt von 8,30 auf 8,15, `c162` bleibt bei 5,06. Das ist ein gezielter Vergleich, kein vollständiger Gate-Lauf.

**Kontrollsatz.** Ein Durchgang mit `scripts/photo-gate.sh --split fresh-check` auf dem festgelegten Kandidaten. Von 136 Exporten änderten sich sieben. Ein Fehler und zwei Warnungen. Bei `exph` steigt der Median der Abweichung der Reglerwirkung von 3,9528 auf 3,9634 ΔE00. Die Zunahme von 0,0106 überschreitet die Toleranz von 0,0100. Warnungen auf `f14` und `f21`. Der Export `f03/exph` ist bytegleich zu Schritt 1. Über die acht Fotos sinkt der Median des positiven Halo90-Überschusses von 0,208 auf 0,201 L*. Vor Schritt 1 waren es 0,042. Die Zunahme von rund 0,159 übersteigt weiterhin das Budget von 0,15. Keine Abstimmung auf den Kontrollsatz.

## Was die Zeichnung schützt

Die erste Schulter greift an der Lampe gar nicht. Die Verschiebung der Helligkeitskurve liegt dort bei −0,69 EV. Es gibt keinen Dunkelzuschlag, den das Aufhellen zurücknehmen könnte. Bei n00 dagegen ändert schon eine schwache Rücknahme die ganze Kurve. In der +1-Probe steigt ihr Gewicht von null auf 0,023. Der Kandidat blendet deshalb das erste Viertel des Gewichts zusätzlich weich ein.

Ein lokaler heller Grundwert allein ergab in der Vorschau 15,13 L* Lampenkontrast, aber einen sichtbaren dunklen Rand an der Deckenleuchte von `c193`. Halo90 relativ zu Lichter 0 stieg von 1,45 auf 2,03. Eine Bedingung für die Größe der hellen Fläche ließ in einem Versuch sechs Kontrastflecken auf zwei Bildern übrig.

Der Kandidat liest je sechs gegenüberliegende Paare im ursprünglichen Bild, bis zum Radius des Strukturfilters. Nur eine von beiden Seiten heller eingefasste Stelle zählt. Die schwächere Seite begrenzt, wie viel Zeichnung aus dem lokalen Mittel der vierten Potenzen zurückkommen darf. Die vorhandene Kantengewichtung dämpft den Eingriff an starken Kanten. So bleibt der Saumwert von `c193` in der Vorschau bei 1,45. Der GPU-Test `highlights_keep_enclosed_detail_in_raised_whites` prüft eine einseitige Kante und einen Streifen der gleichen Helligkeit getrennt.

Der verbleibende Saumbefund betrifft eine andere Wirkung. Die Paarprüfung kann dunklere Struktur innerhalb einer Lichtquelle schützen. Die großflächige Helligkeitsänderung aus Schritt 1 bleibt erhalten. Für eine weitere Untersuchung auf Entwicklungsbildern die Änderung des Grundtons getrennt vom lokalen Kantenprofil messen.
