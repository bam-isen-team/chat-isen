# Infrastructure GCP

Cette base Terraform reprend le schéma : VPC/subnet en `europe-west9`, Load Balancer HTTPS global avec certificat géré et Cloud Armor, backend Rust sur VM derrière un NEG zonal, VM STUN/TURN, Cloud SQL PostgreSQL privé, bucket privé, Artifact Registry, Secret Manager, IAM et observabilité.

## Avant le déploiement

- Choisir un projet GCP avec facturation active et autoriser les API nécessaires.
- Fournir `project_id`, un nom DNS, et le mot de passe SQL. Ne commitez pas un fichier tfvars contenant un vrai secret.
- Créer un A record DNS qui pointe vers `load_balancer_ip` après le premier apply. Le certificat ne sera actif qu'après propagation DNS.
- Publier une image backend dans Artifact Registry. Le backend doit écouter sur `0.0.0.0:8080` et répondre `200` sur `/health`.
- Ajouter une version à chacun des deux secrets après déploiement (`DATABASE_URL` et `JWT_SECRET`), puis mettre en place leur lecture au démarrage du conteneur. Les secrets sont créés sans version afin que leurs valeurs restent hors du state Terraform. Le compte de service backend ne peut lire que ces deux secrets.
- Configurer TURN avec identifiants temporaires (TURN REST) et le port relay `49152-65535`; l'image TURN n'est pas fournie dans ce dépôt.

## Commandes

```sh
cp terraform.tfvars.example terraform.tfvars
# éditer terraform.tfvars, puis :
terraform init
terraform fmt -recursive
terraform plan
terraform apply
```

Pour une première itération, `backend_image` peut être omis, mais l'image par défaut `backend:latest` doit déjà exister. Renseigner `turn_image` pour lancer un conteneur TURN. Les VMs sont dans une seule zone, comme dans le schéma; ce n'est pas une configuration hautement disponible.

## Éléments à compléter selon l'environnement

GitHub Actions peut utiliser Workload Identity Federation en renseignant `github_repository`. L'identité est limitée à ce dépôt et peut publier dans Artifact Registry et déployer Firebase Hosting. Il reste à configurer les workflows dans le dépôt. La création du site Firebase Hosting reste à rattacher au projet Firebase choisi. Le bucket de fichiers est privé avec accès uniforme.

Les règles Cloud Armor sont volontairement permissives par défaut pour permettre l'accès à l'application; ajouter les règles anti-abus attendues avant une mise en production. Le secret SQL fourni par variable est conservé dans le state Terraform: utiliser un backend state chiffré et à accès restreint.
