package dev.po.remote.lab

/** The prototypes, in the order the floating button goes through them. */
val DESIGNS = listOf(
    Design("P1", "Atelier", "Le combo : accueil « situation », barre flottante vivante, Deck qui monte, Pulse à balayer") { demo, dark -> AtelierDesign(demo, dark) },
    Design("P2", "Spaces", "5 espaces au balayage sur le contenu, dock qu'on gratte, vue d'ensemble en tirant l'en-tête") { demo, dark -> SpacesDesign(demo, dark) },
    Design("P3", "Foyer", "La conversation au centre ; la ligne de marée : → lieux, ← activité, ↑ contrôles") { demo, dark -> FoyerDesign(demo, dark) },
    Design("P4", "Cockpit", "Tableau de bord vivant, l'urgent sous le pouce, cartes qui se répondent sur place") { demo, dark -> CockpitDesign(demo, dark) },
)
