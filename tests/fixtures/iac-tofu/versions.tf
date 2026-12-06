terraform {
  required_version = ">= 1.8"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 6.20"
    }
    tls = {
      source  = "hashicorp/tls"
      version = "~> 3.4"
    }
  }
}

# Plans run without an AWS account: credentials come from the environment
# (`ci/check.sh` sets fake ones) and nothing is looked up.
provider "aws" {
  region                      = var.region
  skip_credentials_validation = true
  skip_requesting_account_id  = true
  skip_metadata_api_check     = true
  skip_region_validation      = true

  default_tags {
    tags = {
      Service     = "shop"
      Environment = var.environment
    }
  }
}
