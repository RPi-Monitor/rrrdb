# P220 — Spike stockage et API de `COMPUTE`, avant tout code de calcul

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P220 — Spike stockage et API de `COMPUTE`, avant tout code de calcul

**But :** établir où l'expression RPN est stockée dans le fichier RRD
(probes oracle + lecture du format amont ; `ds_def` seul ne suffit visiblement
pas) et comment `rrdtool create` la reçoit.

**Critère d'arrêt :** si le stockage n'est pas compatible avec le reste du
crate (taille de fichier, lecteur cible), `COMPUTE` est reporté par décision
écrite plutôt qu'implémenté de façon bancale.

Si le spike conclut : proposer l'API typée (expression validée contre les
noms des autres DS du même fichier, auto-référence et cycles rejetés à la
validation, opérateurs limités à ceux sondés) et la soumettre à validation
humaine **avant** P221.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
