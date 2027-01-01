---
title: "L'assistant IA"
description: "L'assistant IA du back-office d'obop : ce qu'il sait faire, les quatre niveaux de ce qu'il peut faire seul, ce qu'il ne peut pas atteindre, ce qui quitte votre instance, et comment l'utiliser avec votre propre clé."
lead: "Posez des questions sur vos propres enregistrements avec des mots simples, ou dites ce qui doit changer. Vous choisissez ce qu'il peut faire seul, et seule une personne peut approuver."
eyebrow: "Dans le back-office"
---

Le back-office d'obop a un assistant IA. Il fait partie de la version libre et gratuite sous AGPL-3.0-only, comme tout le reste d'obop. Il répond dès que la personne qui exploite l'instance y a connecté un modèle d'IA : voir [L'utiliser avec votre propre clé](#l-utiliser-avec-votre-propre-cle).

## Où il en est aujourd'hui

- L'assistant est nouveau. Nous l'avons testé avec un script qui remplace le modèle d'IA, pas encore avec un vrai modèle.
- Aucun modèle d'IA n'est connecté dans l'essai gratuit : l'assistant n'y répond donc pas.
- Les formules d'hébergement avec un quota d'IA sont une proposition. Elles ne sont ni décidées, ni proposées à la vente, ni facturées ; voir [Tarifs](/pricing/).

## Ce qu'il sait faire

Ouvrez-le avec le bouton _Assistant IA_ de la barre du haut, ou avec Ctrl+J (Cmd+J sur un Mac), et écrivez ce que vous voulez savoir ou ce qui doit se passer.

<figure class="shot">
<img src="/pictures/assistant/chat.fr.png" alt="L'assistant dans le back-office. Une personne demande quelles pistes sont encore ouvertes et reçoit une liste de quatre pistes avec leur total. Elle demande ensuite une nouvelle piste pour un café, et une carte indique que cette modification attend une approbation." width="640" height="880" loading="lazy">
<figcaption>Le vrai back-office avec des données d'exemple. Les réponses de cette image viennent d'un script, pas d'un modèle d'IA.</figcaption>
</figure>

- **Il répond à partir de vos enregistrements.** Demandez quelles pistes sont encore ouvertes et ce qu'elles valent ensemble. Il ne voit les noms et les adresses e-mail que sous la forme de jetons de substitution : il ne peut donc pas chercher un contact par son nom. Demandez par le titre d'une piste ou le numéro d'une commande. Une ligne au-dessus de la réponse s'ouvre et montre les outils qu'il a utilisés.
- **Il crée et modifie des enregistrements.** Un contact, une tâche, un devis. C'est vous qui décidez de ce qui se fait sans vous demander, voir plus bas.
- **Il utilise les mêmes commandes que vous.** Chaque application apporte ses commandes : l'assistant peut donc aussi travailler avec une nouvelle application.
- **Il a vos droits, et jamais plus.** Une application ou un enregistrement qui vous est fermé l'est aussi pour l'assistant quand il travaille pour vous.

## Ce qu'il peut faire seul

Un administrateur choisit l'un des quatre niveaux pour toute l'instance, sous _Personnaliser, IA_. Une nouvelle instance commence avec _Assistant_.

<div class="levels">

| Niveau                  | Se fait tout de suite                       | Attend une personne                                                                                                                                    |
| ----------------------- | ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Lecture seule           | Lire et répondre                            | Rien. Il ne peut rien modifier.                                                                                                                        |
| Lecture et propositions | Lire, créer et modifier des enregistrements | Rien. Il ne peut ni confirmer, ni envoyer, ni payer, ni supprimer, et il ne peut pas changer un statut.                                                |
| Assistant               | Lire et répondre                            | Chaque modification                                                                                                                                    |
| Complète                | Lire, créer et modifier des enregistrements | Toute autre étape [à sa portée](#ce-qu-il-ne-peut-pas-atteindre), par exemple confirmer une commande, changer un statut ou supprimer un enregistrement |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.fr.png" alt="La page IA de Personnaliser : un interrupteur qui active l'assistant, et un curseur avec les quatre positions Lecture seule, Lire et préparer, Assistant et Total. Il est sur Assistant." width="672" height="276" loading="lazy">
<figcaption>Les quatre niveaux dans Personnaliser.</figcaption>
</figure>

## Il n'approuve jamais ses propres modifications

Une modification en attente se trouve dans vos approbations. La demande montre ce qui changerait, qui l'a faite et quand. Seule une personne peut l'approuver ou la rejeter, et seulement une personne qui a le droit de faire cette modification. L'assistant n'a aucun moyen d'approuver quoi que ce soit, et il ne peut pas changer son propre niveau.

<figure class="shot">
<img src="/pictures/assistant/approval.fr.png" alt="Une demande dans les approbations : un agent demande à créer une piste, avec un revenu attendu de 4800.00, l'étape Nouveau et le titre Café Nordlicht : nouvelles tables. En dessous se trouvent les boutons Rejeter et Approuver et créer." width="448" height="420" loading="lazy">
<figcaption>La modification de la première image. Rien n'est créé avant qu'une personne n'appuie sur le bouton.</figcaption>
</figure>

Une demande que personne ne traite prend fin après 7 jours, et rien ne s'est passé.

## Ce qu'il ne peut pas atteindre

À tous les niveaux, et quelle que soit la personne qui demande, ceci ne fait pas partie de ses outils :

- les utilisateurs et leurs droits, les mots de passe, les clés, les jetons, les appareils connectés et les moyens de se connecter
- le journal de sécurité, les connexions à d'autres systèmes, et l'installation ou la mise à jour d'applications
- l'application Ressources humaines, ainsi que la paie ou l'évaluation de crédit si une application les apporte un jour
- toute étape qui demande les droits d'un responsable, d'un approbateur ou d'un administrateur, par exemple valider une facture

Vous faites cela vous-même, dans le même back-office. Les applications Feuilles de temps, Planification et Notes de frais ne sont pas sur cette liste : l'assistant y travaille avec vos droits, comme partout ailleurs.

## Ce qui quitte votre instance, et où cela va

Aucun modèle d'IA ne tourne à l'intérieur d'obop. Pour vous répondre, votre instance envoie du texte au modèle qui lui a été connecté.

- **Ce que vous écrivez est envoyé mot pour mot**, avec jusqu'à 30 messages précédents de la même conversation et une description de ses outils.
- **Ce que renvoie un outil est envoyé aussi, mais les données personnelles sont remplacées.** Un champ marqué comme donnée personnelle arrive sous la forme d'un jeton de substitution comme `CONTACT_NAME_1`. Les champs marqués comme sensibles, par exemple les RH et la santé, ne sont pas envoyés. Votre instance remet les vrais noms avant de vous montrer la réponse.
- **Le texte libre est envoyé tel quel.** Un titre ou une description n'est pas marqué comme donnée personnelle : un nom que quelqu'un y a écrit n'est donc pas remplacé. Il en va de même pour vos propres messages : n'y écrivez pas ce que le modèle ne doit pas voir.
- **Sur votre propre serveur, c'est vous qui choisissez où le texte va.** Il va à la seule adresse que vous indiquez, et à aucune autre. SpaceCorps n'est pas sur ce chemin.

obop garde vos conversations dans la base de données de votre instance. Les conditions du fournisseur fixent combien de temps il garde ce qu'il a reçu. Dans obop, vous seul pouvez ouvrir vos conversations, même un administrateur ne le peut pas ; une personne qui exploite la base de données elle-même peut les lire. Un administrateur voit dans le journal de sécurité quand et combien de fois vous avez utilisé l'assistant, mais pas ce que vous avez écrit. Vous pouvez supprimer une conversation à tout moment. obop ne supprime pas encore de lui-même les anciennes conversations.

## L'utiliser avec votre propre clé

Sur votre propre serveur, l'assistant a besoin de deux réglages de plus : l'adresse et la clé d'un fournisseur de modèle. Avec Docker, supprimez l'ancien conteneur, puis démarrez-le de nouveau avec la commande que vous utilisiez, la même image et tous ses réglages. Seules les deux lignes `OBOP_AI` sont nouvelles :

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` supprime le conteneur, pas vos enregistrements : ils sont dans PostgreSQL. Avec Docker Compose, ajoutez les deux réglages dans `docker-compose.yml`, sous `environment` du service `obop`, puis lancez `docker compose up -d`.

L'adresse doit comprendre l'API Messages d'Anthropic ; ce peut aussi être un proxy à vous. Elle doit commencer par `https://`, avoir un certificat valide et mener à une adresse IP publique : obop refuse une adresse d'un réseau privé ou de la même machine. Le fournisseur vous facture directement, et obop n'y ajoute rien. Tous les réglages sont dans la documentation, sous [Utiliser l'assistant IA](/docs/assistant/). Si vous n'en voulez pas, `OBOP_AI=off` le retire de l'instance.

Vous préférez utiliser un agent que vous avez déjà ? Donnez-lui son propre jeton : voir [Agents](/docs/agents/).
