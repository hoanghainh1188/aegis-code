resource "aws_db_subnet_group" "orders" {
  name       = "shop-orders"
  subnet_ids = [aws_subnet.app_a.id, aws_subnet.app_c.id]
}

resource "aws_db_instance" "orders" {
  identifier                 = "shop-orders"
  engine                     = "postgres"
  engine_version             = "17.4"
  instance_class             = "db.t4g.medium"
  allocated_storage          = 50
  db_name                    = "orders"
  username                   = "shop"
  password                   = var.db_password
  db_subnet_group_name       = aws_db_subnet_group.orders.name
  vpc_security_group_ids     = [aws_security_group.db.id]
  storage_encrypted          = true
  multi_az                   = true
  backup_retention_period    = 7
  deletion_protection        = true
  auto_minor_version_upgrade = true
  copy_tags_to_snapshot      = true
  skip_final_snapshot        = false
  final_snapshot_identifier  = "shop-orders-final"
}
