# The certificate the storefront presents to the payment gateway's mTLS
# endpoint. The gateway pins this key: a new key means a new onboarding with
# the provider, so the key must never be regenerated.
resource "tls_private_key" "gateway_client" {
  algorithm   = "ECDSA"
  ecdsa_curve = "P256"
}

resource "tls_self_signed_cert" "gateway_client" {
  key_algorithm   = tls_private_key.gateway_client.algorithm
  private_key_pem = tls_private_key.gateway_client.private_key_pem

  subject {
    common_name  = "shop-web.internal"
    organization = "Shop"
  }

  validity_period_hours = 8760
  early_renewal_hours   = 720

  allowed_uses = [
    "digital_signature",
    "client_auth",
  ]
}

resource "aws_ssm_parameter" "gateway_client_cert" {
  name   = "/shop/${var.environment}/gateway-client-cert"
  type   = "SecureString"
  key_id = "alias/shop-parameters"
  value  = tls_self_signed_cert.gateway_client.cert_pem
}
