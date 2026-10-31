# Tâche courante

- **Étape active :** P32 — Implémenter `create` pour un cas minimal (`PLAN.md`)
- **État :** P31 terminée et clôturée (`VALIDÉ P31` reçu) ; P32 en attente de `DÉMARRE P32`
- **Dernière étape validée :** P31 — écriture d'un fichier minimal vérifié : `RrdFile::write_to` sur le modèle de format (`src/format.rs`), `write_skeleton` délègue à l'image (`5975bea`) ; faits oracle affinés : heartbeat en ulong natif (union 8 octets), NaN `0xFFF8_0000_0000_0000` pour les inconnues, ordre `pdp_prep.scratch` (0=unknown_sec, 1=value), section data non double-alignée sur armhf (`header_size = 556`), `cur_row = 0` déterministe (ADR-014, `de03411`) ; oracle `rrdtool info`/`dump` vert sur x86_64/i686/armhf (docker), fichier tronqué rejeté ; couverture combinée 100 % lignes/branches de production ; mutation 229 tués / 3 équivalents (ADR-012) / 34 non viables ; `run-tests.sh` persiste `RUSTUP_HOME`/`CARGO_HOME` dans le volume docker, ce qui corrige le timeout du job CI arm/v7 (`e3a2741`).
- **En attente de l'utilisateur :** `DÉMARRE P32`
- **Prochaine action :** présenter le périmètre de P32 (`create` minimal depuis un `CreateSpec` validé : création réussie, inspection externe, chemin absent/inaccessible, fichier existant avec erreur `FileExists` et option de remplacement, création interrompue sans fuite de fichier temporaire) avant tout travail.
