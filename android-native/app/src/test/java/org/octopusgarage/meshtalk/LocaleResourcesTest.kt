package org.octopusgarage.meshtalk

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class LocaleResourcesTest {
    // The default Gradle unit test working directory is the app module.
    private val res = File("src/main/res")
    private val locales = mapOf(
        "en" to "values",
        "es" to "values-es",
        "pt-BR" to "values-pt-rBR",
        "ja" to "values-ja",
        "ko" to "values-ko",
        "zh-Hans" to "values-zh",
        "zh-Hant" to "values-b+zh+Hant",
        "yue" to "values-b+yue",
    )

    @Test fun appLanguagesMatchTheDesktopAndEveryPlaceholderHasTheSameType() {
        val desktop = File("../../frontend/src/lib/i18n.ts").readText()
            .substringAfter("export const SUPPORTED_LANGUAGES = [").substringBefore("]")
        assertEquals(locales.keys, Regex("\"([\\w-]+)\"").findAll(desktop).map { it.groupValues[1] }.toSet())
        val config = File(res, "xml/locale_config.xml").readText()
        assertEquals(locales.keys, Regex("android:name=\"([\\w-]+)\"").findAll(config)
            .map { it.groupValues[1] }.toSet())
        val files = File(res, "values").listFiles()!!.filter { it.readText().contains("<string name=") }
        assertTrue(files.isNotEmpty())
        for (file in files) {
            val expected = fields(file)
            for ((language, directory) in locales) {
                val actual = fields(File(res, "$directory/${file.name}"))
                assertEquals("$language ${file.name}", expected, actual)
            }
        }
    }

    @Test fun lostDeviceStepsUseTheDesktopCommandInEachLanguage() {
        for ((language, directory) in locales) {
            val desktop = File("../../frontend/src/locales/$language.json").readText()
                .substringAfter("\"linkDevice\": {").substringBefore("\n  }")
            val instructions = File(res, "$directory/devices.xml").readLines()
                .single { it.contains("name=\"lost_device_steps\"") }
            for (field in listOf("title", "rekey")) {
                val label = desktop.substringAfter("\"$field\": \"", "").substringBefore('"')
                assertTrue("$language $field", label.isNotBlank() && instructions.contains(label))
            }
        }
    }

    private fun fields(file: File): Map<String, List<String>> {
        val entries = Regex("""<string name="(\w+)">(.+?)</string>""").findAll(file.readText()).toList()
        assertTrue(file.name, entries.isNotEmpty())
        val fields = entries.associate { match ->
            assertTrue(match.value, match.groupValues[2].isNotBlank())
            match.groupValues[1] to Regex("""%\d+\$[ds]""").findAll(match.groupValues[2]).map { it.value }.sorted().toList()
        }
        assertEquals(file.name, entries.size, fields.size)
        return fields
    }
}
