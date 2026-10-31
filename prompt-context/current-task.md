# Tâche courante

- **Étape active :** P03 — Prototype « go/no-go » de la liaison Perl ↔ Rust (`PLAN.md`)
- **État :** non démarrée
- **Dernière étape validée :** P02 — squelette RRD `0003` en Rust natif (layout C avec padding d'alignement) reconnu par l'oracle `rrdtool` 1.7.2/1.11.0 sur amd64, arm64 et armhf (Docker/QEMU, code monté en volume). `run-tests.sh` affiche le rapport sur stdout, images env Docker buildées une seule fois. Contrat `javascriptrrd` (magic float offset 16, version 0003) asserté en tests ; validation end-to-end prévue en P51.
- **En attente de l'utilisateur :** `DÉMARRE P03`
- **Prochaine action :** présenter le périmètre du prototype P03 (fonction Rust triviale exposée en ABI C, appelée depuis C puis depuis Perl sur la cible réelle ; choix du mécanisme de liaison consigné dans `decisions.md`).
