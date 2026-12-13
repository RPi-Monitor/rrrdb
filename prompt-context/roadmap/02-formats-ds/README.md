# Plans d’extension des types DS

Le crate prend actuellement en charge `GAUGE` et `DERIVE`. Les types `COUNTER`, `ABSOLUTE`, `DCOUNTER`, `DDERIVE` et `COMPUTE` sont les extensions envisagées; les templates de RPi-Monitor 2.13 n’en utilisent pas. Les fonctions de consolidation déjà visées par le lecteur (`AVERAGE`, `MIN`, `MAX`, `LAST`) ne font pas partie des manques.

## Contrat commun

- Aucune sémantique ne doit être déduite uniquement d’un commentaire de code : la documentation RRDtool et les sondes de l’oracle font foi.
- Chaque type retenu doit avoir ses cas PDP testés et une comparaison différentielle avec RRDtool.
- L’extension de l’API reste additive, conformément au contrat P22; les types écartés restent rejetés explicitement.
- La compatibilité cible est le format RRD `0003` lu par le `javascriptrrd` embarqué dans RPi-Monitor 2.13. RRDtool reste un outil de test uniquement.
- Chaque étape est indépendante et attend une validation humaine avant la suivante.

Les plans P200–P241 ci-dessous portent l’intégralité du périmètre et des critères de chaque étape.
