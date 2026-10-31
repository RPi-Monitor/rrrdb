# Tâche courante

- **Étape active :** P31 — Écrire un fichier minimal (`PLAN.md`)
- **État :** P30 terminée et clôturée (`VALIDÉ P30` reçu) ; P31 en attente de `DÉMARRE P31`
- **Dernière étape validée :** P30 — format RRD `0003` modélisé en types privés (`src/format.rs`) : encodage endian/tailles natif, 7 structures avec aller-retour testé, `compute_layout` ; `write_skeleton`/`skeleton_len` délèguent à ces types (`2f7d6c1`) ; métrique de couverture combinée multi-largeurs à 100 % lignes/branches sans exclusion (ADR-013, `a062607`) ; docker amd64/arm64/armhf verts incl. oracle `rrdtool` ; mutation 213 tués / 3 équivalents (ADR-012) / 31 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P31`
- **Prochaine action :** présenter le périmètre de P31 (écriture d'un fichier minimal via les types privés, comparaison des métadonnées avec l'oracle, fichier tronqué, erreurs d'écriture) avant tout travail.
