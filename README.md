# SafeView

แอปดูกล้อง Hikvision (NVR) ในร้าน แบบ Hik-Connect · Rust + egui · ใช้บน Windows / Mac

## ดาวน์โหลดตัวล่าสุด
GitHub → แท็บ **Actions** → งาน build ล่าสุดที่เป็นสีเขียว → ส่วน **Artifacts** → `safeview-windows` (ได้ไฟล์ `safeview.exe`)

## ทำงานกับร้าน
- ต่อ NVR ในวง LAN เดียวกัน (ISAPI + RTSP) · ค่าเริ่ม NVR `192.168.1.100` · กล้องแคชเชียร์ = ช่อง 1
- ฟีเจอร์แรกที่กำลังทำ: เลือกบิลจาก CC.OS แล้วเปิดคลิปกล้องแคชเชียร์ ณ เวลาบิล

## สั่งงานด้วยคำสั่ง หรือด้วย Claude (MCP)
`vigil status`, `vigil show all`, `vigil clip --bill NO` … และ `vigil mcp-setup` เพื่อให้ Claude Desktop สั่งงานได้ → [docs/cli-mcp-th.md](docs/cli-mcp-th.md)

## เอกสารแผนงาน
BMAD docs อยู่ใน repo `jthanav/cc-pos` → `docs/bmad/safeview/`

## build เอง
```
cargo run --release
```

## รหัสผ่านและการล็อกแอป
- รหัสผ่านกล้องและกุญแจ CC.OS ใน `state.json` ถูกเข้ารหัส กุญแจถอดรหัสอยู่ใน Windows Credential Manager หรือ macOS Keychain (รายการชื่อ `Vigil`)
- เปิดแอปรุ่นนี้ครั้งแรก รหัสเดิมที่ยังไม่เข้ารหัสจะถูกเข้ารหัสให้เอง
- Mac จะถามขอใช้ Keychain อีกครั้งหลังอัปเดตแอป ให้กด Always Allow
- ตั้งรหัสล็อกแอปที่ Settings › App lock and passwords · ถ้าลืมรหัส ต้องลบรหัสผ่านกล้องแล้วใส่ใหม่
- โค้ดอยู่ใน `src/vault.rs` และ `src/app/lock.rs` · บน Linux (ใช้พัฒนาเท่านั้น) กุญแจอยู่ในไฟล์ `vault.json`
