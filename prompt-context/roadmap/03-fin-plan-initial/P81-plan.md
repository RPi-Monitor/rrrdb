# P81 — CI et règles de protection

**État initial :** à préparer.

## Objectif

Reprendre les critères de l’étape initiale, les vérifier contre l’état actuel du dépôt, puis réaliser uniquement cette étape. Inclure le câblage CI i686 de la campagne mutants (ADR-030 / P64 A14), sans dupliquer l’étape d’audit P121.

## Plan de travail

### P81 — CI et règles de protection

La CI doit exécuter au minimum : formatage, lint, tests normaux, tests différentiels disponibles, couverture, campagne de mutants, et tests ciblés sur les plateformes prises en charge. Les seuils ne doivent pas pouvoir être abaissés silencieusement.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
