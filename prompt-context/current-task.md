# Tâche courante

- **Étape active :** P33 — Étendre `create` aux profils du périmètre (`PLAN.md`)
- **État :** P32 terminée et clôturée (accord explicite reçu pour les deux commits) ; P33 en attente de `DÉMARRE P33`
- **Dernière étape validée :** P32 — `create(&CreateSpec)` (`d58418a`) : validation, image construite en mémoire (`build_image`, check de layout avant allocation), écriture atomique temp+rename sans fuite ni fichier partiel, `FileExists` sans `overwrite` (ADR-005), `Timestamp::Now` → `last_up` courant ; oracle `rrdtool info`/`dump` vert sur x86_64/i686/armhf (docker) ; couverture combinée 100 % lignes/branches de production ; mutation 235 tués / 3 équivalents (ADR-012) / 37 non viables (le survivant `ds_cnt*rra_cnt` tué par un test multi DS/RRA).
- **En attente de l'utilisateur :** `DÉMARRE P33`
- **Prochaine action :** présenter le périmètre de P33 (étendre `create` aux profils de l'inventaire P00 : RRA `AVERAGE` à différents `pdp_per_cdp`/rows issus de l'inventaire, une fixture par famille de profil, comparaison des métadonnées avec l'oracle) avant tout travail.
