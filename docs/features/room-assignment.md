# 构件房间归属人工纠正

## 使用

在构件的「房间」页签点「修改所属房间」。先核对构件参考号和自动、人工、生效三种结果。来自成员的归属可以进入实际构件处理。房间按在册 FRMW 参考号区分，同号房间需要同时核对 SITE 和参考号。房间名称和房间码只用于展示。

房间浏览器中先选 SITE 和房号，再进入房间，按专业、交付单元、非单元类型或具体构件勾选。父级勾选包含已加载完整分页内符合筛选的实际构件，折叠不改变范围。筛选变更后重新选择。单批上限 20,000 件。支持新增、移除、替换和设置主房间。多房时选择主房间，移除最后一间必须明确确认。提交前填写原因，核对预览的构件、原房间、目标房间及授权 SITE。批量失败不保存部分结果。

在「归属纠正记录与批量复核」核对状态和历史批次。重算改变构件的自动房间集合时，人工结果继续生效并进入待复核。可以确认保留、重新指定或恢复最新自动计算。整批撤销还原操作以前的人工设置，原来没有人工设置的构件恢复到当前计算结果。该批次之后任一构件有过新操作，整批撤销会被拒绝。

构件明细工作表给出自动、人工、生效、主房间、来源及复核状态。单元表显示人工调整数和待复核或失效数。房间列表区分自动和生效计数、移入和移出。明细页导出本房全部专业，查找和折叠只改变屏幕展示。要导出多房，请在清单中先筛选。旧服务或直连模式未校验人工归属，导出标注该限制。

## 接口

模型服务沿用项目、MDB 和命名空间三项身份校验。查看和导出免 SITE 写权限。操作人由数据服务签发的短期普华票据确定。预览和写入均重新按构件及受影响房间的主 OWNER 解析 SITE 后检查 DB User 授权。

| 路由 | 用途 |
|---|---|
| GET /api/v1/element/rooms | 返回自身及后代的生效房间、实际来源构件和人工纠正信息。人工指定不捏造几何面板和强度。 |
| GET /api/v1/rooms/overview | 房间浏览器清单。启用人工纠正时包含 assignment_revision。 |
| GET /api/v1/spatial/rooms?member_counts=1 | 生效成员数和分库计数。 |
| GET /api/v1/spatial/rooms/{refno}/tree | 保留专业、单元及叶子分页，人工移入可包含房间包围盒之外的有几何构件。 |
| POST /api/v1/rooms/assignments/resolve | refnos 数组，按需传 descendants、all_corrections、revision。返回房间字典 rooms、构件 rows 和 revision。 |
| POST /api/v1/rooms/assignments/preview | 传 batch、reason、edit。返回变更清单、受影响 SITE 和 revision，不写库。 |
| POST /api/v1/rooms/assignments/apply | 传同一请求和预览的 revision。支持 add、remove、replace、set_primary。 |
| POST /api/v1/rooms/assignments/review | confirm 确认保留当前人工结果，并以最新计算集为基准。 |
| POST /api/v1/rooms/assignments/revert | reset 按构件恢复自动结果，undo 按 undo_batch 撤销原批次。 |
| GET /api/v1/rooms/assignments/history | 通过 start 和 limit 分页，按提交顺序倒序，返回 rows 和 more。 |

edit 包含 action、refnos，可带 from、to、primary、allow_empty、undo_batch。批次号限 1 至 96 个英文字母、数字或下划线，原因限 1 至 500 个字符。请求超时按相同批次和相同内容重试。409 时刷新并重新预览，401 重新登录，403 检查受影响 SITE 授权，422 检查对象和操作，503 检查持久化或配置。人工状态为 automatic、confirmed、pending、invalid。自动提资对已确认构件取人工主房间，覆盖专业显式值，待复核、失效或缺少必要房间码时整批拦截。手工输入房间码的提资仍独立处理。

## 升级和恢复

1. 在隔离环境备份项目持久库并验证可恢复。保留旧版应用和服务。已有 room_relate 自动关系不回写，不需要转换几何数据。首次写入创建 room_assignment_override 和 room_assignment_history，按项目、MDB 与命名空间隔离。
2. 依次升级 gen-model、rs-server、plant-ui，模型端使用持久 rocksdb。两项服务默认关闭功能，确认版本相容并暂停提资后，通过各自进程环境设置 PLANT_ROOM_ASSIGNMENTS=1 并重启。不要把登录票据、端点或密钥写进仓库。
3. 验证清单版本、权限拒绝、预览、保存、重启、撤销、重算复核和三张表。检查自动提资预览的房间号和来源。两端配置必须一致，真实写入和提资需在获授权的现场验收。
4. 回退前暂停所有房间写入和提资，备份两张纠正表及原始关系。同步关闭两个服务的功能开关并重启，保留纠正记录。旧版本只认识自动结果，核实差异后再恢复业务。恢复时应使用同一时点的项目库和纠正历史，重新比对归属和预览结果。
