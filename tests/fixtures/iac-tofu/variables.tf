variable "region" {
  description = "AWS region of the shop."
  type        = string
  default     = "ap-northeast-1"
}

variable "environment" {
  description = "Deployment environment."
  type        = string
  default     = "production"
}

variable "admin_cidr" {
  description = "Office network allowed to reach the hosts over SSH."
  type        = string
  default     = "203.0.113.0/24"
}

variable "db_password" {
  description = "Master password of the orders database."
  type        = string
  sensitive   = true
  default     = "offline-plan-only"
}
