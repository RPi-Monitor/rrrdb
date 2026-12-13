# Directives de dépôt et d’architecture pour les agents IA

Ce document décrit l’organisation du dépôt et les consignes applicables à toute IA intervenant sur cette crate Rust.

## 1. Structure du dépôt

```text
rrrdb/
├── .github/                     # CI/CD
├── docs/                        # Documentation technique et utilisateur
├── prompt-context/              # Pilotage, roadmap et décisions IA
│   ├── roadmap.md               # Source unique de l’avancement
│   ├── roadmap/                 # Un plan détaillé par étape, par phase
│   ├── README.md                # Index du contexte projet
│   ├── decisions.md             # Décisions d’architecture validées
│   ├── RULES.md                 # Qualité du code et contrôles
│   └── STRATEGIE_TESTS.md       # Couverture et mutation testing
├── reports/                     # Rapports générés, ignorés par Git
├── src/                         # Code Rust
├── tests/                       # Tests unitaires et d’intégration
├── AGENTS.md                    # Présentes directives
├── Cargo.toml
├── Cargo.lock
└── README.md
```

Les guides de référence destinés aux utilisateurs restent dans `docs/`. Les rapports générés restent dans `reports/`.

## 2. Prise de contexte obligatoire

- Avant toute modification, lire `prompt-context/README.md`, `prompt-context/roadmap.md`, le plan détaillé de l’étape active, `prompt-context/RULES.md` et `prompt-context/decisions.md`.
- Avant d’écrire des tests, lire `prompt-context/STRATEGIE_TESTS.md`.
- Lire les documents de `docs/` cités par le plan actif.
- Ne pas lire `VIBE_CODDING_REX.md`.
- Les fichiers dont le nom contient des majuscules ne sont modifiés ou déplacés qu’avec l’accord explicite de l’utilisateur. **Exception limitée à R00 :** l’utilisateur a autorisé leur modification ou déplacement pour réaliser la réorganisation documentaire. Cette exception expire à la clôture de R00.

## 3. Roadmap et progression

- `prompt-context/roadmap.md` est l’unique source de vérité pour l’étape en cours et les étapes restantes. Ne pas recréer de fichier `current-task.md` ni de copie du plan actif.
- Les étapes se traitent dans l’ordre de la roadmap, une à la fois. Chaque plan détaillé se trouve sous `prompt-context/roadmap/<phase>/` et porte son identifiant au début de son nom (`Pxxx-...`).
- Une entrée reste dans la roadmap jusqu’à sa validation explicite (`VALIDÉ Pxxx`). Les plans détaillés restent en place comme définition et historique de l’étape; seule leur entrée de suivi est retirée de `roadmap.md`.
- Une recommandation d’audit ne vaut pas ordre de modifier le code : vérifier le constat, présenter les options et demander une décision lorsqu’un point est discutable ou hors périmètre.

## 4. Règles de code et de tests

- Les règles de code et les commandes de validation sont définies dans `prompt-context/RULES.md`.
- Les objectifs de couverture et de mutation sont définis dans `prompt-context/STRATEGIE_TESTS.md`.
- Respecter les couches, interfaces, conventions et pratiques de test déjà présentes dans le dépôt.

## 5. Langue et commandes shell

- Interaction avec l’utilisateur et documents de pilotage (`AGENTS.md`, `prompt-context/`) : français.
- Commentaires de code, messages d’erreur et documentation utilisateur (`README.md`, `docs/`) : anglais.
- Préfixer les commandes shell avec `rtk` lorsque c’est pertinent (ex. `rtk git status`, `rtk ls`, `rtk grep`, `rtk diff`).

## 6. Règle de conduite (PREPARE / DEMARRE / COMMIT / VALIDÉ)

Pour chaque étape :

1. À la réception de `PREPARE`, présenter l’objectif, les fichiers prévus et les vérifications, puis demander explicitement `DEMARRE Pxxx`. Aucun travail ne commence avant cette autorisation.
2. Après `DEMARRE Pxxx`, réaliser uniquement cette étape. Avant chaque commit, présenter les changements et demander explicitement `COMMIT`.
3. Après `COMMIT`, effectuer les vérifications pertinentes, présenter les résultats et le diff selon `STRATEGIE_TESTS.md` §8, puis demander `VALIDÉ Pxxx`.
4. Si les critères échouent, l’étape reste ouverte. Ne pas passer à l’étape suivante.
5. Après `VALIDÉ Pxxx` uniquement, effectuer immédiatement la mise à jour correspondante dans `prompt-context/roadmap.md` puis créer son commit de clôture dédié. La mise à jour se limite à retirer l’entrée validée et à désigner la prochaine étape active. Elle ne modifie aucun fichier de code, de test, de documentation utilisateur ni aucun autre document de pilotage. Le commit porte exclusivement `prompt-context/roadmap.md` et le message `docs: close Pxxx in roadmap (Pxxx)`. La réponse `VALIDÉ Pxxx` vaut accord explicite pour cette modification et pour ce commit précis; elle n’autorise aucun autre commit ni aucune modification hors périmètre.

Un changement de conception ou une action d’audit jugée inappropriée exige une décision explicite de l’utilisateur; consigner toute décision d’architecture applicable dans `decisions.md`.

## 7. Convention de commit

Privilégier un commit atomique par unité logique, sans mélanger des étapes non liées. Aucun commit sans accord explicite préalable de l’utilisateur, sauf le commit de clôture autorisé par `VALIDÉ` comme décrit ci-dessus.
