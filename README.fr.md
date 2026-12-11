<p align="center">
  <img src="data/icons/io.github.gillesmagneville.ZfsToolbox.svg" alt="ZFS Toolbox" width="160">
</p>

<h1 align="center">ZFS Toolbox</h1>

<p align="center">
🇬🇧 <a href="README.md">English version</a>
</p>

<p align="center">
<strong>Une application native, de bureau et de terminal, pour gérer OpenZFS sous Linux</strong>
</p>

<p align="center">

![GitHub release](https://img.shields.io/github/v/release/gillesmagneville/zfs-toolbox)
![GitHub stars](https://img.shields.io/github/stars/gillesmagneville/zfs-toolbox)
![GitHub forks](https://img.shields.io/github/forks/gillesmagneville/zfs-toolbox)
![GitHub issues](https://img.shields.io/github/issues/gillesmagneville/zfs-toolbox)
[![CI](https://github.com/gillesmagneville/zfs-toolbox/actions/workflows/ci.yml/badge.svg)](https://github.com/gillesmagneville/zfs-toolbox/actions/workflows/ci.yml)

</p>

<p align="center">

![License](https://img.shields.io/badge/License-GPL--3.0--only-blue.svg)
![Platform](https://img.shields.io/badge/Linux-Debian%20%7C%20Ubuntu%20%7C%20RHEL-orange)
![OpenZFS](https://img.shields.io/badge/OpenZFS-Linux-2A6DB2)
![GTK](https://img.shields.io/badge/GTK-4%20%2B%20libadwaita-3584E4)
![Rust](https://img.shields.io/badge/Rust-stable-B7410E)
![Languages](https://img.shields.io/badge/Languages-EN%20%7C%20FR%20%7C%20DE%20%7C%20ES-informational)
![Status](https://img.shields.io/badge/Status-Stable-success)

</p>

<p align="center">

Gérez pools, datasets, snapshots, réplication, clés de chiffrement et santé des disques depuis une seule fenêtre, sur cet ordinateur ou sur des serveurs joints en SSH, ou depuis un terminal derrière un bastion d'administration.

Tous les réglages d'OpenZFS sont à portée de main, expliqués et vérifiés — **sans jamais donner les droits root à la session de bureau**.

</p>

---

## Téléchargement

**Dernière version stable : [v1.3.3](https://github.com/gillesmagneville/zfs-toolbox/releases/tag/v1.3.3)**

ZFS Toolbox est disponible en paquets prêts à l'emploi pour Linux. OpenZFS lui-même doit être installé (`zfsutils-linux` sur Debian et Ubuntu, `zfs` sur Red Hat).

**Debian 12+ / Ubuntu 22.04+ — 64 bits**

[Télécharger `zfs-toolbox_1.3.3_amd64.deb`](https://github.com/gillesmagneville/zfs-toolbox/releases/download/v1.3.3/zfs-toolbox_1.3.3_amd64.deb)

```bash
sudo apt install ./zfs-toolbox_1.3.3_amd64.deb
```

SHA-256 :

```text
f36cae0fa2a2bcada587671d7065c291a96de42899b1013a11cc80e561574090
```

**RHEL 9 / Rocky / Alma et dérivées — 64 bits**

[Télécharger `zfs-toolbox-1.3.3-1.x86_64.rpm`](https://github.com/gillesmagneville/zfs-toolbox/releases/download/v1.3.3/zfs-toolbox-1.3.3-1.x86_64.rpm)

```bash
sudo dnf install ./zfs-toolbox-1.3.3-1.x86_64.rpm
```

SHA-256 :

```text
40a2a85271e36bab3acedfe248ac0b37f653eb11c42d8be70f70bdfd1d967e57
```

**Toute distribution récente — AppImage**

[Télécharger `ZFS_Toolbox-1.3.3-x86_64.AppImage`](https://github.com/gillesmagneville/zfs-toolbox/releases/download/v1.3.3/ZFS_Toolbox-1.3.3-x86_64.AppImage)

```bash
chmod +x ZFS_Toolbox-1.3.3-x86_64.AppImage
./ZFS_Toolbox-1.3.3-x86_64.AppImage
```

SHA-256 :

```text
7189f0e8a661cdd364230a8bc557a6fdb6c6939445618717c5e27362c20c659a
```

L'AppImage ne contient que l'application : les actions d'administration ont besoin de l'assistant et de sa règle polkit, installés par les paquets `.deb` et `.rpm`. Voir [Installation](#installation).

Si vous voulez simplement utiliser ZFS Toolbox, **vous n'avez pas besoin de le compiler**.

---

## Qu'est-ce qui distingue ZFS Toolbox ?

ZFS Toolbox est fait pour les administrateurs qui veulent tout OpenZFS dans une interface claire, sans renoncer à la sûreté et à la traçabilité de la ligne de commande.

- **Natif** : GTK 4 et libadwaita sur le bureau, une interface terminal complète pour les serveurs
- **Complet** : toutes les commandes et propriétés de `zpool` et `zfs`, avec leur aide et leurs risques
- **Local ou distant** : cet ordinateur, ou des serveurs joints en SSH avec vos propres clés
- **Les mêmes fonctions partout** : chaque action et chaque information dans la fenêtre et dans le terminal
- **Jamais root sur le bureau** : les modifications passent par un petit assistant privilégié à la liste d'opérations fixe
- **Audité** : chaque modification est journalisée (JSON Lines et syslog), avec un numéro de ticket de changement optionnel
- **Automatisation** : snapshots planifiés avec rétention, réplication et alertes de santé, exécutés par un agent systemd
- **Supervision** : un exporteur Prometheus, un tableau de bord Grafana, des notifications du bureau
- **Prêt pour le GitOps** : exportez un serveur en YAML ou Ansible, comparez-le plus tard, appliquez-le ailleurs
- **Multilingue** : français, anglais, allemand et espagnol

---

## Fonctions principales

### Pools et périphériques

Créer, importer, exporter, scrub, trim, initialiser, checkpoint, ajouter, attacher, remplacer, scinder, mettre des périphériques en ligne ou hors ligne, mettre à niveau, donner un nouvel identifiant. L'espace réellement utilisable par les datasets est affiché en premier, à côté du remplissage brut du pool, avec des couleurs qui suivent les seuils d'alerte.

### Datasets et volumes

Créer des systèmes de fichiers et des volumes avec chaque propriété de création en liste, chaque valeur marquée en vert, orange ou rouge selon son risque. Renommer, promouvoir, monter, définir ou hériter n'importe quelle propriété : un bouton ⓘ explique chaque propriété et un crayon la modifie.

### Snapshots et signets

Créer, détruire, restaurer (rollback), cloner, retenir (hold), comparer (`zfs diff`) et mettre en signet (bookmark) des snapshots.

### Réplication

`zfs send` et `zfs receive`, complets, incrémentaux ou repris, vers un autre dataset, un autre serveur de la liste, un hôte joint en SSH ou un fichier, avec la progression, le débit et le temps restant.

### Chiffrement natif

Charger, décharger et changer les clés ; les phrases de passe ne passent que par l'entrée standard et ne sont jamais enregistrées.

### Automatisation

Snapshots planifiés avec rétention (derniers, horaires, quotidiens, hebdomadaires, mensuels, annuels), réplication avec reprise et retenues, contrôles de santé (état des pools, erreurs de disque, espace utilisable, âge du scrub), notifications par e-mail et webhook. Ils continuent quand aucune fenêtre n'est ouverte.

### Supervision

Un exporteur Prometheus, des règles d'alerte et un tableau de bord Grafana. ZFS Toolbox vérifie que Prometheus et Grafana répondent et propose de les installer pour vous, depuis les dépôts du système ou en conteneurs.

### Notifications du bureau

Les serveurs que vous suivez notifient ce bureau quand une tâche échoue ou qu'un problème de santé apparaît, même fenêtre fermée ; ZFS Toolbox reste dans la zone de notification.

### État déclaratif

Exportez un serveur en YAML (ou en playbook Ansible), comparez-le plus tard avec le serveur pour voir ce qui a dérivé, et appliquez le plan après relecture.

### Sécurité et audit

Un assistant privilégié à la liste d'opérations fixe, trois classes d'opérations (lecture, standard, sensible), confirmation tapée des actions destructrices, numéros de ticket de changement optionnels, un journal d'audit, et le mot de passe administrateur demandé une fois par fenêtre.

---

<p align="center">
<img src="docs/screenshots/fr/overview.png" width="1100" alt="Fenêtre principale">
</p>

---

# Sommaire

- [Pourquoi ZFS Toolbox ?](#pourquoi-zfs-toolbox-)
- [Comparaison](#comparaison)
- [Pourquoi utiliser ZFS Toolbox ?](#pourquoi-utiliser-zfs-toolbox-)
- [Captures d'écran](#captures-décran)
- [Quoi de neuf ?](#quoi-de-neuf-)
- [Systèmes pris en charge](#systèmes-pris-en-charge)
- [Installation](#installation)
- [Guide d'utilisation](#guide-dutilisation)
- [Architecture et sécurité](#architecture-et-sécurité)
- [Compiler depuis les sources](#compiler-depuis-les-sources)
- [Traductions](#traductions)
- [Documentation](#documentation)
- [Contribuer](#contribuer)
- [Licence](#licence)

---

# Pourquoi ZFS Toolbox ?

OpenZFS est puissant, mais ses réglages sont nombreux, certains sont irréversibles, et une erreur sur un pool de production coûte cher. La ligne de commande donne tout sans rien expliquer ; la plupart des outils graphiques n'en donnent qu'une partie, souvent par une interface web qui tourne en root.

ZFS Toolbox montre d'un coup d'œil tout l'état d'un serveur, explique chaque propriété et ses risques avant que vous la changiez, demande confirmation pour ce qui ne peut pas être défait et garde la trace de qui a fait quoi. Il fonctionne de la même façon sur un poste de travail, sur des serveurs joints en SSH et depuis un terminal derrière un bastion d'administration ; il convient donc aussi aux sites aux règles de sécurité strictes (ISO 27001, hébergement de données de santé).

---

# Comparaison

| Fonction | ZFS Toolbox | `zfs` / `zpool` à la main | Interface web de NAS |
|:-----------|:---------------:|:----------------------:|:----------------------:|
| Toutes les commandes et propriétés d'OpenZFS | ✅ | ✅ | ⚠️ |
| Aide et risques de chaque propriété | ✅ | ❌ | ⚠️ |
| Application de bureau native | ✅ | ❌ | ❌ |
| Interface terminal (SSH, bastion) | ✅ | ✅ | ❌ |
| Plusieurs serveurs en SSH | ✅ | ⚠️ | ⚠️ |
| Pas de serveur web tournant en root | ✅ | ✅ | ❌ |
| Journal d'audit et tickets de changement | ✅ | ❌ | ⚠️ |
| Snapshots, rétention, réplication | ✅ | ⚠️ (scripts) | ✅ |
| Métriques Prometheus et Grafana | ✅ | ❌ | ⚠️ |
| Export YAML / Ansible et dérive | ✅ | ❌ | ❌ |
| Fonctionne sur une installation Linux existante | ✅ | ✅ | ❌ (système dédié) |
| Libre et open source (GPL-3.0) | ✅ | ✅ | variable |

---

# Captures d'écran

<table>
<tr>

<td align="center" width="50%">

<b>Pools : espace utilisable, santé, organisation</b><br><br>

<img src="docs/screenshots/fr/pools.png" alt="Pools">

</td>

<td align="center" width="50%">

<b>Datasets et volumes</b><br><br>

<img src="docs/screenshots/fr/datasets.png" alt="Datasets">

</td>

</tr>

<tr>

<td align="center" width="50%">

<b>Santé, avec Grafana</b><br><br>

<img src="docs/screenshots/fr/health-dark.png" alt="Santé">

</td>

<td align="center" width="50%">

<b>Automatisation : snapshots, réplication, alertes</b><br><br>

<img src="docs/screenshots/fr/automation.png" alt="Automatisation">

</td>

</tr>

<tr>

<td align="center" width="50%">

<b>Création d'un dataset, chaque propriété expliquée</b><br><br>

<img src="docs/screenshots/fr/create-dataset.png" alt="Créer un dataset">

</td>

<td align="center" width="50%">

<b>Installation de Prometheus et Grafana</b><br><br>

<img src="docs/screenshots/fr/monitoring-install.png" alt="Prometheus et Grafana">

</td>

</tr>

<tr>

<td align="center" colspan="2">

<b>Interface terminal (SSH, bastion)</b><br><br>

<img src="docs/screenshots/fr/terminal.png" width="900" alt="Interface terminal">

</td>

</tr>
</table>

---

## Pourquoi utiliser ZFS Toolbox ?

Le fonctionnement est simple :

```text
          Fenêtre GTK  ·  interface terminal (zfs-toolbox-tui)
                              │
          lit sous votre ─────┼─────── modifie via
          compte              │        zfs-toolbox-helper
          (zfs/zpool -H -p)   │        (polkit, sudo, commande SSH forcée…)
              ┌───────────────┴────────────────┐
              ▼                                ▼
        Cet ordinateur                 Serveurs en SSH
              │                                │
              ├──► zfs-toolbox-agent   (snapshots, rétention, réplication, alertes)
              ├──► zfs-toolbox-exporter ──► Prometheus ──► Grafana
              └──► journal d'audit  (/var/log/zfs-toolbox/audit.log, syslog)
```

La lecture ne demande jamais de droits d'administrateur. Chaque modification passe par l'assistant, qui ne connaît qu'une liste fixe d'opérations, valide chaque nom et lance `zfs` et `zpool` sans shell.

ZFS Toolbox est donc particulièrement utile quand vous voulez **voir, modifier et automatiser** OpenZFS sur un ou plusieurs serveurs en confiance, sans donner les droits root à une interface web et sans perdre la trace de qui a changé quoi.

---

# Quoi de neuf ?

La version **1.3.4** : **quitter garde les notifications du bureau** (les serveurs suivis sont toujours vérifiés et l'icône revient dans la zone de notification à l'ouverture de session) ; une nouvelle entrée, *Quitter et arrêter les notifications du bureau*, les met en pause.

La version **1.3.3** : chaque fenêtre de configuration s'ouvre avec le **curseur dans son premier champ** et **Entrée valide**, et la fenêtre *À propos* tient sur une seule page, avec les crédits sous le texte de la licence.

La version **1.3.2** : les datasets dont le point de montage contient un **caractère accentué** se montent, les formulaires de création **recommandent formD** comme normalisation Unicode (et *Créer un pool* propose utf8only et normalization), et les listes de choix n'affichent plus `&apos;` à la place d'une apostrophe.

La version **1.3.1** : l'installation de Prometheus et Grafana **montre sa progression** en direct, ne s'arrête plus sur un dépôt APT tiers cassé, et démarre l'exporteur pour que Grafana n'affiche plus seulement « No data ».

La version **1.3.0** : Prometheus et Grafana sont installés par ZFS Toolbox lui-même, **depuis les dépôts** du système (en ajoutant le dépôt de Grafana Labs ou EPEL si besoin) ou **en conteneurs** (Podman installé s'il manque), après un avertissement indiquant que l'installation du système va être modifiée ; les commandes pour le faire à la main sont données pour chaque façon séparément.

La version **1.2.0** ajoute le **choix de la langue** de l'interface (*Langue…* dans le menu principal, `L` dans le terminal) et corrige des fenêtres affichées en anglais à cause de catalogues de traduction plus anciens.

La version **1.1.0** apporte :

- le **mot de passe administrateur demandé une fois par fenêtre**, rendu à la fermeture de la fenêtre, au verrouillage de l'écran ou après 30 minutes ;
- **Grafana** depuis la page Santé et la zone de notification ;
- la **vérification de Prometheus et Grafana**, et leur installation depuis les paquets du système ;
- le **maintien dans la zone de notification** à la fermeture de la fenêtre, et le démarrage dans celle-ci.

La version **1.0** était la première version publique : pools, datasets, snapshots, envoi/réception, chiffrement, agent d'automatisation, export déclaratif, exporteur Prometheus, couleurs d'état et aide pour chaque propriété.

Voir le [CHANGELOG](CHANGELOG.md) (en anglais) et les [notes de version](https://github.com/gillesmagneville/zfs-toolbox/releases) pour la liste complète des changements de chaque version.

---

# Systèmes pris en charge

| Famille | Version minimale | Paquet |
| --- | --- | --- |
| Debian, Ubuntu et dérivées | Debian 12, Ubuntu 22.04 | `.deb` |
| Red Hat, Rocky, Alma et dérivées | 9 (avec EPEL) | `.rpm` |
| Toute distribution récente | glibc 2.35 | AppImage |

OpenZFS lui-même doit être installé (`zfsutils-linux` sur Debian et Ubuntu,
`zfs` sur Red Hat). Les versions minimales sont GTK 4.4, libadwaita 1.1 et
Pango 1.46.

---

# Installation

Téléchargez le paquet de votre système depuis la page **Releases**, puis :

```bash
sudo apt install ./zfs-toolbox_<version>_amd64.deb        # Debian, Ubuntu
sudo dnf install ./zfs-toolbox-<version>-1.x86_64.rpm     # RHEL 9 et dérivées
```

Les paquets installent la fenêtre (`zfs-toolbox`), l'interface terminal
(`zfs-toolbox-tui`), l'assistant et sa règle polkit, l'agent
d'automatisation et son timer (`zfs-toolbox-agent.timer`, activé), et
l'exporteur (installé mais arrêté).

L'AppImage ne contient que l'application :

```bash
chmod +x ZFS_Toolbox-<version>-x86_64.AppImage
./ZFS_Toolbox-<version>-x86_64.AppImage
```

---

# Guide d'utilisation

## Modes d'utilisation

Chaque information et chaque action est disponible dans tous les modes :

- **application GTK** (`zfs-toolbox`) sur l'ordinateur qui porte les pools ;
- **application GTK pilotant des serveurs distants en SSH** ;
- **interface terminal** (`zfs-toolbox-tui`), pour les serveurs sans
  bureau ou joints par un bastion d'administration.

Les serveurs sont listés dans `/etc/zfs-toolbox/servers.toml` (pour tous
les utilisateurs) et `~/.config/zfs-toolbox/servers.toml` (votre propre
liste) ; voir [`data/examples/servers.toml`](data/examples/servers.toml).
Chaque serveur indique comment les droits d'administrateur sont obtenus
pour les modifications : aucun (lecture seule), délégation `zfs allow`,
`sudo` restreint à l'assistant, compte SSH à commande forcée, polkit,
exécution en root (`direct`), ou la commande propre au site.

L'application vérifie ce que chaque serveur permet à la connexion. Les
actions impossibles sont grisées avec leur raison : serveur en lecture
seule, règle `sudo` absente, assistant non installé, ou permission
`zfs allow` qui vous manque sur ce dataset. La page Vue d'ensemble résume
tout cela et a un bouton pour tester l'assistant.

| Élévation | Comment les modifications s'exécutent |
| --- | --- |
| `none` | Lecture seule. |
| `zfs-allow` | `zfs` s'exécute sous votre compte, dans la limite de ce que délègue `zfs allow`. Les pools, le montage et les paramètres du module restent hors de portée. Journalisé dans `~/.local/state/zfs-toolbox/audit.log`. |
| `polkit` | `pkexec zfs-toolbox-helper` (cet ordinateur seulement ; demande le mot de passe administrateur). |
| `sudo-helper` | `sudo -n zfs-toolbox-helper` ; demande une règle `NOPASSWD` pour l'assistant seul (voir ci-dessous). |
| `forced-command` | Compte SSH dont le `authorized_keys` force l'assistant. |
| `direct` | Vous êtes root : l'assistant s'exécute directement. |
| `custom` | `elevation_command` suivie de l'assistant. |

Exemple de règle `sudo` (`/etc/sudoers.d/zfs-toolbox`) :

```
%zfsadmins ALL=(root) NOPASSWD: /usr/libexec/zfs-toolbox/zfs-toolbox-helper
```

```sh
zfs-toolbox-tui --list-servers
zfs-toolbox-tui --server nas
```

## Paramètres du module

La page Réglages liste chaque paramètre du module noyau ZFS avec sa
valeur actuelle. Une modification s'applique tout de suite ; cochez
*Aussi à chaque démarrage* pour l'écrire aussi dans
`/etc/modprobe.d/zfs-toolbox.conf` (une ligne `options zfs` par paramètre,
le fichier appartient à ZFS Toolbox). Quand le système de fichiers racine
est sur ZFS, reconstruisez ensuite l'initramfs (`update-initramfs -u` ou
`dracut -f`) pour que la valeur soit utilisée avant l'import du pool.

## Automatisation

Les snapshots planifiés, leur rétention et les réplications sont exécutés
sur chaque serveur par `zfs-toolbox-agent`, lancé toutes les 15 minutes
par `zfs-toolbox-agent.timer` (activé par les paquets `.deb` et `.rpm`).
Ils continuent quand aucune interface n'est ouverte. Ils se règlent depuis
la page (GTK) ou l'onglet (terminal) *Automatisation*, ou depuis le menu
d'un dataset, et sont enregistrés dans `/etc/zfs-toolbox/automation.toml`
(voir [`data/examples/automation.toml`](data/examples/automation.toml)).

- **Snapshots** : `ztb-AAAA-MM-JJ_HHMM` (UTC) à la fréquence choisie. La
  rétention garde les *n* derniers snapshots, puis le plus récent de
  chacune des dernières heures, journées, semaines, mois et années. Elle
  ne supprime que les snapshots `ztb-…` de l'agent, jamais ceux qui sont
  retenus (hold).
- **Réplication** : `zfs send | zfs receive -s -u`, vers un dataset du
  même serveur ou en SSH (en root, avec une clé dédiée). Le premier
  transfert est complet, puis incrémental (`-I`). Les transferts
  interrompus reprennent. Les datasets chiffrés sont envoyés bruts par
  défaut, la cible n'a donc jamais besoin de la clé. Une retenue
  (`ztb-repl-<nom>`) garde le snapshot de base sur la source, et la cible
  a sa propre rétention.
- **Alertes de santé** : à chaque passage, même sans aucune tâche, l'agent
  vérifie chaque pool : pas ONLINE, erreurs de lecture, d'écriture ou de
  somme de contrôle sur un disque ou erreurs de données, remplissage brut
  du pool au-delà d'un seuil (80 % par défaut), espace réellement
  utilisable par les datasets qui s'épuise (avertissement à 80 %,
  critique à 90 % par défaut), dernier scrub plus ancien qu'une limite
  (35 jours par défaut). L'espace utilisable est l'AVAIL du dataset racine
  du pool, les réservations (volumes non dynamiques, `refreservation`)
  comptent donc comme occupées ; les datasets limités par leur propre
  `quota` ou `refquota` sont vérifiés aussi. Un problème est notifié quand
  il apparaît et quand il est résolu. Désactiver un contrôle est une
  modification sensible.
- **Zone de notification** : tant que ce bureau suit des serveurs, fermer
  la fenêtre ne ferme que la fenêtre : ZFS Toolbox reste dans la zone de
  notification (StatusNotifierItem) et y démarre à l'ouverture de
  session. Un clic sur son icône ouvre la fenêtre ; le menu du clic droit
  l'ouvre ou quitte. Quitter (aussi Ctrl+Q) garde les notifications du
  bureau et ZFS Toolbox revient dans la zone de notification à
  l'ouverture de session ; « Quitter et arrêter les notifications du
  bureau », dans le même menu ou le menu principal, les met en pause
  jusqu'à la prochaine ouverture de ZFS Toolbox. Les agents et les
  exporteurs de métriques des serveurs sont des services système et
  continuent dans tous les cas.
  L'icône demande un hôte StatusNotifierItem : KDE, Xfce, Cinnamon, MATE
  et Ubuntu en ont un ; sur les autres systèmes GNOME, installez et
  activez l'extension AppIndicator (`gnome-shell-extension-appindicator`).
  Sans hôte, fermer la fenêtre quitte l'application et les notifications
  continuent d'arriver.
- **Notifications** : par e-mail (le `sendmail` du serveur) et vers un
  webhook (JSON ; l'URL est gardée dans `/etc/zfs-toolbox/webhook`, mode
  0600), quand une tâche échoue ou refonctionne et quand un problème de
  santé apparaît ou est résolu, ou après chaque passage. *Envoyer un
  message de test* vérifie la chaîne.

Ce que l'agent a fait en dernier est dans
`/var/lib/zfs-toolbox/agent-state.json`, affiché par les deux interfaces.
Chaque passage est aussi inscrit dans le journal système et dans le
journal d'audit (`via: agent`). `zfs-toolbox-agent --dry-run` montre ce
qui serait fait.

### Notifications du bureau

Une notification du bureau n'a de sens que sur l'ordinateur devant lequel
vous êtes : elle se règle donc là, par utilisateur, et jamais sur les
serveurs. Dans le groupe *Notifications du bureau* de la page
*Automatisation* (ou l'onglet 7 de l'interface terminal), *Afficher sur ce
bureau* ajoute le serveur affiché à `~/.config/zfs-toolbox/notify.toml` et
active le timer utilisateur `zfs-toolbox-notify.timer`. Toutes les
5 minutes, même application fermée, il lance `zfs-toolbox-tui notify`,
qui lit l'état de l'agent de chaque serveur suivi (cet ordinateur
directement, les serveurs distants en SSH, avec les mêmes entrées de
`servers.toml` et les mêmes clés que l'application) et affiche une
notification (`notify-send`, ou D-Bus via `gdbus`) quand une tâche
échoue, qu'un problème de santé apparaît, qu'un serveur devient
injoignable, ou quand l'un d'eux est résolu. La clé SSH doit être
utilisable sans invite depuis la session systemd de l'utilisateur (une clé
dans l'agent SSH du bureau, ou une clé dédiée).

Dans une simple session SSH ou console, sans bureau, ces actions sont
grisées avec leur raison : suivez plutôt les serveurs depuis le bureau, ou
comptez sur l'e-mail et le webhook.

## État déclaratif

La page (GTK) ou l'onglet (terminal) *Configuration* exporte un serveur
dans un fichier YAML : ses pools, ses datasets et volumes avec leurs
propriétés locales, et son automatisation. Gardez le fichier en gestion de
versions, comparez-le plus tard avec le serveur pour voir ce qui a dérivé,
ou appliquez-le à un autre serveur. Voir
[`data/examples/state.yaml`](data/examples/state.yaml).

Comparer un fichier avec un serveur montre un plan avant toute
modification : datasets à créer, propriétés à définir ou à rendre à
l'héritage, automatisation à mettre à jour. Seuls les datasets listés dans
le fichier sont gérés : les autres sont listés et laissés tels quels, et
rien n'est jamais détruit. Ce qui ne peut être choisi qu'à la création
d'un dataset (chiffrement, sensibilité à la casse…) est listé comme une
étape à faire à la main. Appliquer le plan passe par l'assistant comme
toute autre modification, avec le même numéro de ticket et le même
journal d'audit.

La même chose est disponible en ligne de commande, pour les scripts et les
chaînes GitOps :

```sh
zfs-toolbox-tui --server nas export -o nas.yaml       # ou --ansible
zfs-toolbox-tui --server nas plan nas.yaml            # code de sortie 2 en cas de dérive
zfs-toolbox-tui --server nas apply nas.yaml --ticket CHG-1234 --yes
```

L'export Ansible est un playbook utilisant le module
`community.general.zfs`, pour les sites qui déploient déjà avec Ansible.

## Métriques

`zfs-toolbox-exporter` sert l'état d'un serveur au format texte de
Prometheus : taille, occupation, fragmentation et santé des pools, erreurs
des périphériques, scrubs et resilvers (état, progression, fin, erreurs),
datasets (espace, montage, clé de chiffrement), nombre de snapshots et
snapshot le plus récent par dataset, ARC et L2ARC, et tâches de l'agent
(dernier passage, dernier succès, résultat). Il tourne sans droits
d'administrateur (`DynamicUser`) et lit ZFS au plus toutes les 10 secondes,
quel que soit le nombre de collecteurs.

L'exporteur est installé mais arrêté. Démarrez-le depuis le groupe
*Métriques* de la page (GTK) ou de l'onglet (terminal) *Automatisation* :
il écoute sur `127.0.0.1:9811` par défaut, pour que seul le serveur
lui-même (un proxy inverse, node_exporter) puisse le lire. Écouter sur une
autre adresse, comme `0.0.0.0:9811`, révèle l'organisation du serveur au
réseau et est classé comme modification sensible, tout comme arrêter
l'exporteur. L'adresse est gardée dans `/etc/zfs-toolbox/exporter.toml`.

```sh
zfs-toolbox-tui --server nas metrics            # affiche les métriques de n'importe quel serveur
/usr/libexec/zfs-toolbox/zfs-toolbox-exporter --textfile \
    /var/lib/prometheus/node-exporter/zfs.prom  # pour node_exporter, depuis un timer
```

[`data/examples/prometheus-alerts.yml`](data/examples/prometheus-alerts.yml)
contient des règles d'alerte : pool pas en ligne, erreurs de périphérique
ou de données, pool presque plein (brut), espace utilisable faible
(`zfs_space_used_ratio`, avertissement et critique), scrub de plus de
35 jours, tâches de snapshot et de réplication en échec ou en retard. Les
problèmes trouvés par les contrôles de santé de l'agent sont exportés
aussi (`zfs_toolbox_alerts_active`,
`zfs_toolbox_alert_since_timestamp_seconds`).

### Grafana

[`data/grafana/zfs-toolbox-dashboard.json`](data/grafana/zfs-toolbox-dashboard.json)
(installé dans `/usr/share/zfs-toolbox/grafana/`) est un tableau de bord
pour ces métriques : vue d'ensemble (ZFS lisible, pools pas en ligne,
erreurs de disque, pool le plus plein, alertes de santé, tâches en échec),
espace, état et fragmentation des pools, jours depuis le dernier scrub,
erreurs de disque, progression des scrubs, plus gros datasets, âge et
nombre de snapshots, taille et taux de succès de l'ARC, tâches et alertes
actives. Il demande la source de données Prometheus et permet de choisir
un ou plusieurs serveurs. Importez-le dans Grafana (*Dashboards → New →
Import*), ou enregistrez-le depuis le menu du groupe *Métriques*
(*Enregistrer le tableau de bord Grafana…*) ou avec
`zfs-toolbox-tui grafana -o FICHIER`.

Une fois Grafana en marche, la ligne *Grafana* en haut de la page *Santé*
ouvre le tableau de bord dans le navigateur (*Ouvrir Grafana*). Son menu
« ⋮ » règle l'adresse de Grafana, par exemple `http://127.0.0.1:3000`, et
l'instance de chaque serveur (la cible Prometheus de son exporteur, pour
n'afficher que ce serveur). Elles sont enregistrées pour l'utilisateur
dans `~/.config/zfs-toolbox/grafana.toml` ; un administrateur peut les
définir pour tous dans `/etc/zfs-toolbox/grafana.toml` :

```toml
url = "https://grafana.example.org"

[instances]
nas = "nas.example.org:9811"
```

À l'ouverture de la fenêtre, et avant d'ouvrir Grafana, ZFS Toolbox
vérifie que Prometheus (`http://127.0.0.1:9090` par défaut) et Grafana
répondent. Sinon, il indique que les métriques ne peuvent pas être
consultées et propose de les installer sur cet ordinateur, de deux
façons. Chacune a son propre bouton *Copier les commandes* (les commandes
de cette façon seulement), et *Installer…* ouvre un avertissement qui dit
en une phrase ce qui change dans le système, puis les détails, à
confirmer. Le mot de passe administrateur est demandé une fois par
fenêtre.

- **Depuis les dépôts** (recommandé) : les paquets `prometheus` et
  `grafana`, installés en administrateur via l'assistant et lancés comme
  services. Debian et Ubuntu ont `prometheus`, mais Grafana n'est que
  dans le dépôt de Grafana Labs (apt.grafana.com) ; RHEL 9 a `grafana`
  dans AppStream, mais Prometheus n'est que dans EPEL. Quand ce dépôt
  manque, l'installation l'ajoute d'abord, et sa confirmation donne son
  adresse, les fichiers écrits et, pour Grafana Labs, l'empreinte de sa
  clé (`B53A E77B ADB6 30A6 8304 6005 963F A277 1045 8545`) : la clé est
  téléchargée en HTTPS et refusée si son empreinte diffère, et la source
  `/etc/apt/sources.list.d/grafana.sources` (format deb822, jamais
  l'ancien `.list` sur une ligne) ne fait confiance qu'à cette clé.
  Ajouter un dépôt est une opération sensible (une politique de site
  peut exiger un ticket). Ensuite : un job de collecte `zfs-toolbox` et
  les règles d'alerte dans `/etc/prometheus/prometheus.yml` (sauvegardé
  d'abord, vérifié avec `promtool`), la source de données et le tableau
  de bord provisionnés dans Grafana, Grafana à l'écoute sur 127.0.0.1
  quand il est installé à ce moment, l'exporteur démarré si besoin, et
  les services activés.
- **En conteneurs** : la pile ci-dessous, lancée sous votre utilisateur
  dans `~/zfs-monitoring`. Quand aucun outil Compose n'est installé,
  Podman est d'abord installé en administrateur (`podman`, `uidmap` et
  `podman-compose` sur Debian et Ubuntu ; sur RHEL, `podman-compose`
  vient d'EPEL, ajouté après la même confirmation).

Refuser une confirmation ramène à l'explication. Qui ne veut pas de
Prometheus ni de Grafana coche *Ne plus demander* dans cette fenêtre :
ZFS Toolbox ne les vérifie ni ne les propose plus au démarrage (à
réactiver dans *Adresse de Grafana…*). Les mêmes installations sont dans
le menu de la ligne Grafana (page Santé), et dans l'interface terminal.

[`data/examples/monitoring/`](data/examples/monitoring/) est une pile
Docker/Podman Compose prête à l'emploi (Prometheus avec les règles
d'alerte, Grafana avec la source de données et le tableau de bord
provisionnés), à l'écoute sur 127.0.0.1 ; voir son README.

---

# Architecture et sécurité

```
crates/
  zfs-core/            Bibliothèque indépendante de toute interface : lance
                       `zfs`/`zpool` en local ou en SSH en mode script
                       (-H -p), analyse leur sortie, valide les noms, lit
                       les listes de serveurs et définit le protocole de
                       l'assistant. Testée unitairement.
  zfs-toolbox-common/  Traductions et libellés partagés par les deux interfaces.
  zfs-toolbox/         L'application GTK4 + libadwaita. Tourne sous l'utilisateur.
  zfs-toolbox-tui/     L'interface terminal (ratatui).
  zfs-toolbox-helper/  Assistant privilégié (pkexec, sudo ou commande forcée).
  zfs-toolbox-agent/   Agent d'automatisation, lancé par un timer systemd.
  zfs-toolbox-exporter/ Exporteur de métriques Prometheus (service systemd).
data/                  .desktop, métadonnées AppStream, règle polkit, icône,
                       unités systemd, fichiers de configuration d'exemple.
po/                    Traductions (gettext).
packaging/             Script de construction de l'AppImage.
```

Lire l'état de ZFS ne demande aucun droit d'administrateur et ne touche
jamais au contenu des données (pas de `zfs diff`, pas de
`zpool status -v`). Chaque modification passe par `zfs-toolbox-helper`,
de même que les lectures lancées à la demande (historique des pools,
statistiques d'E/S, événements, espace par utilisateur, permissions
déléguées, signets), dont le résultat s'affiche dans une fenêtre. Comparer
des snapshots (`zfs diff`) montre des noms de fichiers : c'est donc une
opération sensible, demandée explicitement. L'application envoie une
requête JSON sur l'entrée standard de l'assistant. L'assistant ne connaît
qu'une liste fixe d'opérations, valide chaque nom et lance `zfs`/`zpool`
sans shell.

Les transferts manuels (*Envoyer…* sur un snapshot, *Recevoir un flux…*
sur un dataset) couvrent `zfs send` (complet, incrémental `-i`/`-I` depuis
un snapshot ou un signet, `-R`, `-w`, `-c`, `-L`, `-e`, `-p`, `-h`,
estimation de taille `-n -v -P`, reprise `-t`) et `zfs receive` (`-F`,
`-u`, `-s`, `-o`, `-x`, `-d`/`-e`, `-h`, abandon `-A`). Le flux va vers un
autre dataset du même serveur, vers un dataset d'un autre serveur de la
liste (en passant par cet ordinateur, chaque côté avec sa propre
élévation), vers un hôte joint par le `ssh` du serveur, ou vers un fichier
sur le serveur ou sur cet ordinateur, avec sa progression, son débit et le
temps restant ; il peut être arrêté à tout moment et, avec `-s`, repris
plus tard (le jeton de reprise est lu sur la cible). L'assistant n'écrase
jamais un fichier : il n'en crée que de nouveaux (mode 0600) et ne lit que
des fichiers ordinaires. Envoyer quoi que ce soit hors du serveur, et
écraser une cible (`-F`), sont des opérations sensibles ; `-F` demande
aussi de taper le nom de la cible.

Les opérations sont classées *lecture*, *standard* ou *sensible*
(destruction, restauration, changement de clé…). La politique du site
(`/etc/zfs-toolbox/helper.toml`, voir
[`data/examples/helper.toml`](data/examples/helper.toml)) peut exiger un
numéro de ticket de changement pour les opérations sensibles ou pour
toute modification. Chaque requête, acceptée ou refusée, est inscrite dans
`/var/log/zfs-toolbox/audit.log` (JSON Lines : heure, opérateur, canal,
opération, classe, cibles, ticket, résultat) et envoyée à syslog
(`authpriv`). Les phrases de passe ne passent que par l'entrée standard et
ne sont jamais enregistrées.

Les actions destructrices demandent aussi de taper le nom de ce qui va
être détruit.

Sur la machine locale, le mot de passe est demandé une fois par fenêtre :
la première modification démarre une *session administrateur*
(`zfs-toolbox-helper --session`, via `pkexec`), qui lance ensuite
l'assistant pour chaque modification suivante sans redemander. Les droits
sont rendus à la fermeture de la fenêtre (ou de l'interface terminal),
avec le bouton de verrouillage de la fenêtre (`Ctrl+L` dans l'interface
terminal), au verrouillage de l'écran, ou après 30 minutes sans aucune
modification. Le mot de passe n'est jamais vu ni gardé par l'application ;
chaque requête est vérifiée et auditée comme avant (canal
`pkexec-session`), et les opérations sensibles gardent leur confirmation.
Un site peut désactiver les sessions avec `admin_session = false` dans
`/etc/zfs-toolbox/helper.toml`.

---

# Compiler depuis les sources

Dépendances sur Debian et Ubuntu :

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev gettext
```

Sur Red Hat 9 et dérivées :

```sh
sudo dnf install epel-release && sudo dnf config-manager --set-enabled crb
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel gettext
```

Installez ensuite Rust avec [rustup](https://rustup.rs) et lancez :

```sh
cargo build --release --workspace
scripts/i18n.sh build                    # traductions et fichiers de données
ZFS_TOOLBOX_HELPER=$PWD/target/release/zfs-toolbox-helper \
  target/release/zfs-toolbox
```

Chaque compilation compile les traductions dans `target/data/locale`
(quand gettext est installé), et un programme lancé depuis `target/` les
lit là : les catalogues d'un paquet installé, plus anciens, afficheraient
les fenêtres plus récentes en anglais.

Paquets (construits aussi par la CI à chaque push) :

```sh
cargo deb -p zfs-toolbox --no-build             # demande cargo-deb
cargo generate-rpm -p crates/zfs-toolbox        # demande cargo-generate-rpm
packaging/appimage/build.sh
```

Pousser un tag `v*` publie les trois paquets dans une release GitHub.

## Quand la fenêtre est lente

Quittez d'abord l'application (Ctrl+Q, ou Quitter dans la zone de
notification : sinon la commande ne fait que ramener la fenêtre déjà
ouverte au premier plan), puis :

```sh
ZFS_TOOLBOX_TIMING=1 zfs-toolbox 2>&1 | tee ~/zfs-toolbox-timing.log
```

Le journal donne la durée de chaque étape (lecture du serveur,
construction de chaque page, construction et affichage de chaque menu
d'actions) et chaque fois que la fenêtre a cessé de répondre plus de
0,3 s, avec ce qu'elle faisait.

---

# Traductions

Les textes sources sont en anglais, dans le code et dans `data/*.in`.

- `scripts/i18n.sh update` extrait les textes dans `po/zfs-toolbox.pot` et
  les fusionne dans `po/fr.po`, `po/de.po` et `po/es.po`.
- `scripts/i18n.sh check` échoue quand un texte manque ou est approximatif
  (fuzzy) dans une langue. La CI le lance.
- `cargo test` échoue aussi quand un texte manque, est approximatif ou
  n'a pas ses marqueurs `{}` dans une langue, ou quand un fichier source
  qui appelle gettext n'est pas listé dans `po/POTFILES.in`.

L'interface suit la langue du système (l'anglais quand ce n'est ni le
français, ni l'allemand, ni l'espagnol). Chaque utilisateur peut en
choisir une autre : *Langue…* dans le menu principal de la fenêtre, `L`
dans l'interface terminal. Le choix est gardé dans
`~/.config/zfs-toolbox/language.toml` et s'applique au démarrage suivant,
à la fenêtre, à l'interface terminal et aux notifications du bureau.

En Rust, gardez les textes traduisibles sur une seule ligne, dans
`gettext("…")`, `ngettext("…", "…", n)` ou `gettext_f("… {} …", &[…])`.

Pour ajouter une langue, ajoutez son code à `po/LINGUAS`, lancez
`scripts/i18n.sh update`, traduisez le nouveau `po/<code>.po` et ajoutez
le fichier `.mo` aux listes du paquet dans `crates/zfs-toolbox/Cargo.toml`.

---

# Documentation

| Fichier | Description |
|------|-------------|
| [README.md](README.md) · [🇫🇷](README.fr.md) | Présentation du projet et guide d'utilisation |
| [CHANGELOG.md](CHANGELOG.md) | Historique des versions (en anglais) |
| [docs/coverage.md](docs/coverage.md) | Commandes et réglages d'OpenZFS couverts, et ce qui reste (en anglais) |
| [data/examples/](data/examples/) | Fichiers de configuration d'exemple : serveurs, automatisation, politique de l'assistant, état déclaratif, alertes Prometheus, pile de supervision |
| [data/grafana/](data/grafana/) | Le tableau de bord Grafana |
| [LICENSE](LICENSE) | GNU GPL v3 |

---

# Contribuer

Les contributions sont les bienvenues.

Que vous vouliez signaler un bogue, proposer une fonction, améliorer une traduction ou la documentation, ou proposer du code, votre aide est appréciée : ouvrez une [Issue](https://github.com/gillesmagneville/zfs-toolbox/issues) ou une Pull Request.

---

# Licence

ZFS Toolbox est développé par **Gilles MAGNEVILLE**, avec l'aide de
[Claude.ai](https://claude.ai) (Anthropic).

Distribué selon les termes de la **GNU General Public License v3.0 seulement** (GPL-3.0-only), voir [LICENSE](LICENSE).

---

<p align="center">

⭐ <strong>Si ZFS Toolbox vous est utile, pensez à donner une étoile au projet.</strong>

</p>
