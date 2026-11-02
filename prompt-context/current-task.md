# Tâche courante

- **Étape active :** P34 — Sécuriser la création (`PLAN.md`)
- **État :** P33 terminée et clôturée (`cb2d4ef`) ; P34 en attente de `DÉMARRE P34`
- **Dernière étape validée :** P33 — `create` étendu aux profils du périmètre (`cb2d4ef`) : tests d'intégration `tests/integration/p33_create_profiles.rs` couvrant le profil complet RPi-Monitor (1 DS GAUGE + 5 RRA `AVERAGE` xff=0.5, steps/rows = 1/8640, 6/2880, 60/2016, 180/1488, 360/8784 issus de `INVENTAIRE_P00.md` §3), une fixture par famille RRA, un profil DERIVE `min=0`, comparaison des métadonnées avec l'oracle `rrdtool info`/`dump` (5 blocs `<database>` avec le bon nombre de lignes NaN) ; aucune modification de `src/` (create gérait déjà multi-DS/multi-RRA) ; 92 tests unitaires + 17 intégration OK, clippy/fmt OK ; couverture combinée 100 % lignes ; mutation 235 tués / 3 équivalents (ADR-012) / 37 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P34`
- **Prochaine action :** présenter le périmètre de P34 (gestion des limites de taille, vérifications des conversions, politique de remplacement explicite ADR-005, stratégie temp+rename, erreurs d'E/S reproductibles : erreurs injectées, répertoire non accessible, disque plein simulé, dépassement de taille, absence d'état final partiellement valide) avant tout travail.
