/* SPDX-License-Identifier: GPL-2.0
 * Virtual Clevo ACPI Secondary System Description Table (SSDT)
 * Modeled on clevo-drivers-rs/test/vm/clevo_mock_ssdt.asl.
 */
DefinitionBlock ("clevo_mock_ssdt.aml", "SSDT", 2, "CLEVO", "MOCKDEV", 0x00000001)
{
    Scope (\_SB)
    {
        Device (CLV0)
        {
            Name (_HID, "CLV0001")
            Name (_UID, 0x01)

            Method (_STA, 0, NotSerialized)
            {
                Return (0x0F)
            }

            Name (KBRT, 0x03)
            Name (FEA1, 0x40000000)

            Method (_DSM, 4, Serialized)
            {
                If (Arg0 == ToUUID("93f224e4-fbdc-4bbf-add6-db71bdc0afad"))
                {
                    If (Arg2 == 0x00)
                    {
                        Return (Buffer() { 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF })
                    }
                    If (Arg2 == 0x52) { Return (FEA1) }
                    If (Arg2 == 0x7A) { Return (0x00004000) }
                    If (Arg2 == 0x3D) { Return (KBRT) }
                    If (Arg2 == 0x27)
                    {
                        KBRT = Arg3 & 0xFF
                        Return (0x00000000)
                    }
                }
                Return (0x00)
            }
        }
    }
}
