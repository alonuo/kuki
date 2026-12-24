-- 数据库功能区收缩为仅保留备份/恢复，更新权限说明。
UPDATE permissions
SET description = '数据库整库备份与恢复（仅备份下载/恢复；恢复需确认并自动生成恢复前备份）'
WHERE code = 'db:manage';
