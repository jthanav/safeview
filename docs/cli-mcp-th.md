# สั่งงาน Vigil ด้วยคำสั่ง และด้วย Claude

ในโฟลเดอร์ที่ดาวน์โหลดมีไฟล์ `vigil` (Windows: `vigil.exe`) อยู่คู่กับ `safeview` · **เก็บสองไฟล์นี้ (และ ffmpeg) ไว้โฟลเดอร์เดียวกันเสมอ**

`vigil` ใช้กล้อง รหัส NVR และคีย์ CC.OS ที่ตั้งไว้ในแอปแล้ว ไม่ต้องใส่ซ้ำ และไม่แสดงรหัสออกมา

## ให้ Claude สั่งงาน (MCP)

1. เปิด Terminal (Mac) หรือ Command Prompt (Windows) ในโฟลเดอร์ที่แตก zip
2. Mac ครั้งแรกเท่านั้น: `xattr -dr com.apple.quarantine .`
3. รัน `./vigil mcp-setup` (Windows: `vigil mcp-setup`)
4. ปิด Claude Desktop ให้สนิท แล้วเปิดใหม่

ใช้ Claude Code แทน: `claude mcp add --scope user vigil -- /ที่อยู่เต็ม/vigil mcp`

ตัวอย่างที่พูดกับ Claude ได้
- "กล้องไหนหลุดบ้าง"
- "ขอดูภาพกล้องแคชเชียร์ตอน 10:30"
- "เปิดกล้องหน้าร้านกับลานขึ้นจอ"
- "เปิดภาพตอนบิล 1CS-2612-00012" · "เซฟคลิปบิลนี้ให้หน่อย"

ข้อควรรู้
- ถ้าตั้งรหัสล็อกแอปไว้ ต้องเปิด Vigil และปลดล็อกก่อน คำสั่งและ Claude ถึงจะใช้ได้
- Mac อาจถามให้ `vigil` ใช้ Keychain ครั้งแรกและหลังอัปเดต ให้กด Always Allow
- ใช้ได้กับ Claude ที่รัน **บนเครื่องที่มี Vigil** (Claude Desktop, Claude Code) · claude.ai บนเว็บหรือมือถือเรียก MCP ตัวนี้ไม่ได้
- เครื่องต้องต่อถึง NVR (วง LAN ร้าน หรือ [Tailscale](remote-access-th.md)) เหมือนตัวแอป
- เมื่อ Claude ดูภาพหรือบิล **ภาพและข้อมูลบิล (รวมชื่อลูกค้า) จะถูกส่งไปที่ Claude** · คลิป MP4 เก็บในเครื่อง ไม่ถูกส่ง

## คำสั่ง

| คำสั่ง | ทำอะไร |
|---|---|
| `vigil status` | แอปเปิดอยู่ไหม NVR ตอบไหม กล้องไหนหลุด |
| `vigil cameras` | รายชื่อกล้อง |
| `vigil snapshot แคชเชียร์` | เซฟภาพตอนนี้ · เพิ่ม `--at 10:30` = ภาพย้อนหลัง |
| `vigil clip ch1 --from "yesterday 10:30" --secs 120` | เซฟคลิป MP4 |
| `vigil clip --bill 1CS-2612-00012` | เซฟคลิปของบิล (บิลวันอื่นเพิ่ม `--date yesterday` หรือ `--date 2026-12-20`) |
| `vigil bills` | บิลวันนี้ · `vigil bills สมชาย --date yesterday` |
| `vigil show แคชเชียร์, ลาน` | ขึ้นจอ Live View ในแอป · `vigil show all` = ทุกกล้อง (สูงสุด 16) |
| `vigil play ch1 --at 10:30` | เล่นย้อนหลังในแอป · `vigil play --bill NO` = เล่นตอนบิล |
| `vigil player pause` | `pause` `resume` `seek 10:45` `forward 30s` `back 5m` |
| `vigil open bills` | เปิดหน้า home / live / playback / bills / messages / me |
| `vigil rename ch2 หน้าร้าน` | เปลี่ยนชื่อกล้องในแอป |

- กล้อง: ชื่อ, บางส่วนของชื่อ, id, หรือช่อง `ch1`
- เวลา: `08:00`, `"yesterday 08:00"`, `"2026-12-24 08:00"`, `-10m` (10 นาทีที่แล้ว)
- `show` `play` `open` `rename` จะเปิดแอปให้เองถ้ายังไม่ได้เปิด
- คลิปและภาพอยู่ในโฟลเดอร์ Album (ดูที่อยู่ได้จาก `vigil status`) หรือเลือกเองด้วย `--out`
- คลิปใช้เวลาเซฟเท่าความยาวคลิป เพราะ NVR ส่งภาพที่ความเร็วปกติ
- เพิ่ม `--json` เพื่อเอาผลไปใช้กับโปรแกรมอื่น

รหัสออก: 0 สำเร็จ · 1 ผิดพลาด · 2 พิมพ์คำสั่งผิด · 3 ต่อ NVR ไม่ได้ · 4 รหัส NVR ผิด · 5 ไม่มีข้อมูลช่วงนั้น

## ทำงานอย่างไร
- `vigil` ต่อกับแอปผ่าน 127.0.0.1 (เครื่องเดียวกันเท่านั้น) ด้วยคีย์สุ่มใหม่ทุกครั้งที่เปิดแอป เก็บใน `control.json` ในโฟลเดอร์ข้อมูลของแอป
- โค้ด: `src/commands.rs` (คำสั่งที่ CLI และ MCP ใช้ร่วมกัน) · `src/cli.rs` · `src/mcp.rs` · `src/control.rs` (ช่องสื่อสาร) · `src/app/control.rs` (ฝั่งแอป)
